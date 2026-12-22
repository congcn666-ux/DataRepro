//! `inspect` 用例编排服务：串起输入识别、预检、预览/全量剖析、键统计与规则影响预演（D1-14）。
//!
//! 为 CLI 与未来桌面 Tauri 端共用同一份业务实现。

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Read;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use datarepro_core::assertions::{evaluate_side_assertions, CanonicalRecord};
use datarepro_core::canonical::{canonicalize_raw_cell, CompositeKey};
use datarepro_core::contract::{ContractViolation, ErrorCategory};
use datarepro_core::mapping::{KeyStatisticsReport, KeyUniquenessAnalyzer};
use datarepro_core::profiler::{ProfileScope, TableProfileReport, PREVIEW_ROW_LIMIT};
use datarepro_core::project::ProfileRevision;
use datarepro_core::rules::{compile_contract, CompareContract, IgnoredFieldRule};
use datarepro_core::tabular::{CsvReadOptions, TabularHeaderInfo, TabularRow};
use datarepro_core::ExitCode;
use serde::{Deserialize, Serialize};

use crate::csv_reader::CsvStreamReader;
use crate::hash::{sha256_file_prefixed, sha256_prefixed};
use crate::input_intake::{detect_file_kind_from_prefix, DetectedFileKind};
use crate::profiler_runner::{profile_csv_file, profile_xlsx_file, ProfileMode};
use crate::project_store::ProjectStore;
use crate::xlsx_preflight::{preflight_xlsx, XlsxPreflightReport};
use crate::xlsx_reader::{read_xlsx_rows, XlsxReadError};

/// `inspect` 请求参数。
#[derive(Debug, Clone)]
pub struct InspectRequest {
    pub input_path: PathBuf,
    pub project_dir: Option<PathBuf>,
    pub contract_path: Option<PathBuf>,
    pub full_scan: bool,
    pub key_columns: Vec<String>,
    pub save_revision: bool,
    pub profile_id: Option<String>,
    pub profile_name: String,
    pub edit_reason: String,
    pub csv_options: CsvReadOptions,
}

/// 规则草稿影响预演结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleImpactPreview {
    pub compiled_digest: String,
    pub scope_rows_evaluated: u64,
    pub ignored_fields: Vec<IgnoredFieldRule>,
    pub key_merge_risk_groups: u64,
    pub key_merge_risk_rows: u64,
    pub conversion_error_rows: u64,
    pub first_conversion_error_row: Option<u64>,
    pub assertion_failures_total: usize,
    pub blocking_assertion_failures: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saved_revision: Option<ProfileRevision>,
}

/// `inspect` 完整响应负载。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InspectReport {
    pub detected_kind: DetectedFileKind,
    pub input_digest: String,
    pub scope: ProfileScope,
    pub header: TabularHeaderInfo,
    pub profile: TableProfileReport,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub xlsx_preflight: Option<XlsxPreflightReport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_statistics: Option<KeyStatisticsReport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule_impact_preview: Option<RuleImpactPreview>,
}

/// `inspect` 失败信息（携带退出码、分类和详细冲突列表）。
#[derive(Debug, Clone)]
pub struct InspectFailure {
    pub exit_code: ExitCode,
    pub category: ErrorCategory,
    pub summary: String,
    pub detail: Option<String>,
    pub violations: Vec<ContractViolation>,
}

fn inspect_cancelled(flag: Option<&AtomicBool>) -> bool {
    flag.is_some_and(|f| f.load(Ordering::Relaxed))
}

fn cancelled_inspect() -> InspectFailure {
    InspectFailure {
        exit_code: ExitCode::Incomplete,
        category: ErrorCategory::Cancelled,
        summary: "检查已取消".to_string(),
        detail: None,
        violations: vec![],
    }
}

/// 执行 `inspect` 完整流水线（默认只读，仅在 `save_revision == true` 且无冲突时才冻结修订）。
pub fn run_inspect(req: &InspectRequest) -> Result<InspectReport, InspectFailure> {
    run_inspect_with_cancel(req, None)
}

/// 与 [`run_inspect`] 相同，并在剖析和复读过程中响应取消标志。
pub fn run_inspect_with_cancel(
    req: &InspectRequest,
    cancel_flag: Option<&AtomicBool>,
) -> Result<InspectReport, InspectFailure> {
    if inspect_cancelled(cancel_flag) {
        return Err(cancelled_inspect());
    }
    if !req.input_path.exists() || !req.input_path.is_file() {
        return Err(InspectFailure {
            exit_code: ExitCode::InvalidInput,
            category: ErrorCategory::InvalidInput,
            summary: format!("输入文件不存在: {}", req.input_path.display()),
            detail: None,
            violations: vec![],
        });
    }

    if req.save_revision && (req.project_dir.is_none() || req.contract_path.is_none()) {
        return Err(InspectFailure {
            exit_code: ExitCode::InvalidInput,
            category: ErrorCategory::InvalidInput,
            summary: "启用 --save-revision 必须同时指定 --project 与 --contract".to_string(),
            detail: None,
            violations: vec![],
        });
    }

    // 1. 先按内容魔数识别真实文件类型
    let mut prefix = [0u8; 512];
    let n = File::open(&req.input_path)
        .and_then(|mut f| f.read(&mut prefix))
        .map_err(|e| InspectFailure {
            exit_code: ExitCode::ExecutionError,
            category: ErrorCategory::ExecutionFailed,
            summary: format!("读取输入文件失败: {e}"),
            detail: None,
            violations: vec![],
        })?;
    let detected_kind = detect_file_kind_from_prefix(&prefix[..n]);
    let input_digest = sha256_file_prefixed(&req.input_path).map_err(|e| InspectFailure {
        exit_code: ExitCode::ExecutionError,
        category: ErrorCategory::ExecutionFailed,
        summary: format!("计算输入文件摘要失败: {e}"),
        detail: None,
        violations: vec![],
    })?;

    let mode = if req.full_scan {
        ProfileMode::FullScan
    } else {
        ProfileMode::PreviewOnly
    };

    // 2. 分类型执行预检、剖析并读取用于预演的范围行
    let (header, profile, xlsx_preflight, rows_for_eval): (
        TabularHeaderInfo,
        TableProfileReport,
        Option<XlsxPreflightReport>,
        Vec<TabularRow>,
    ) = match detected_kind {
        DetectedFileKind::CsvText => {
            let (prof, _) =
                profile_csv_file(&req.input_path, &req.csv_options, mode, cancel_flag, None)
                    .map_err(|e| InspectFailure {
                        exit_code: ExitCode::InvalidInput,
                        category: ErrorCategory::InvalidInput,
                        summary: format!("CSV 剖析失败: {e}"),
                        detail: None,
                        violations: vec![],
                    })?;
            if matches!(prof.scope, ProfileScope::PartialCancelled { .. })
                || inspect_cancelled(cancel_flag)
            {
                return Err(cancelled_inspect());
            }
            let mut reader = CsvStreamReader::open_path(&req.input_path, req.csv_options.clone())
                .map_err(|e| InspectFailure {
                exit_code: ExitCode::InvalidInput,
                category: ErrorCategory::InvalidInput,
                summary: format!("CSV 读取失败: {e}"),
                detail: None,
                violations: vec![],
            })?;
            let hdr = reader.header().clone();
            let mut rows = Vec::new();
            let max_rows = if req.full_scan {
                u64::MAX
            } else {
                PREVIEW_ROW_LIMIT
            };
            while (rows.len() as u64) < max_rows {
                if inspect_cancelled(cancel_flag) {
                    return Err(cancelled_inspect());
                }
                match reader.next_row() {
                    Ok(Some(r)) => rows.push(r),
                    Ok(None) => break,
                    Err(e) => {
                        return Err(InspectFailure {
                            exit_code: ExitCode::InvalidInput,
                            category: ErrorCategory::InvalidInput,
                            summary: format!("CSV 读取失败: {e}"),
                            detail: None,
                            violations: vec![],
                        });
                    }
                }
            }
            (hdr, prof, None, rows)
        }
        DetectedFileKind::XlsxContainer => {
            let preflight = preflight_xlsx(&req.input_path).map_err(|e| InspectFailure {
                exit_code: ExitCode::InvalidInput,
                category: ErrorCategory::InvalidInput,
                summary: format!("XLSX 预检失败: {e}"),
                detail: None,
                violations: vec![],
            })?;
            if !preflight.can_replay {
                let detail = serde_json::to_string(&preflight.blockers).ok();
                return Err(InspectFailure {
                    exit_code: ExitCode::InvalidInput,
                    category: ErrorCategory::InvalidInput,
                    summary: format!(
                        "XLSX 结构预检阻断：共发现 {} 项不支持对象",
                        preflight.blockers.len()
                    ),
                    detail,
                    violations: vec![],
                });
            }
            let (prof, _) =
                profile_xlsx_file(&req.input_path, mode, cancel_flag, None).map_err(|e| {
                    if matches!(
                        e,
                        crate::profiler_runner::ProfileRunError::Xlsx(XlsxReadError::Cancelled)
                    ) || inspect_cancelled(cancel_flag)
                    {
                        cancelled_inspect()
                    } else {
                        InspectFailure {
                            exit_code: ExitCode::InvalidInput,
                            category: ErrorCategory::InvalidInput,
                            summary: format!("XLSX 剖析失败: {e}"),
                            detail: None,
                            violations: vec![],
                        }
                    }
                })?;
            if matches!(prof.scope, ProfileScope::PartialCancelled { .. })
                || inspect_cancelled(cancel_flag)
            {
                return Err(cancelled_inspect());
            }
            let read_out = read_xlsx_rows(&req.input_path, cancel_flag).map_err(|e| {
                if matches!(e, XlsxReadError::Cancelled) {
                    cancelled_inspect()
                } else {
                    InspectFailure {
                        exit_code: ExitCode::InvalidInput,
                        category: ErrorCategory::InvalidInput,
                        summary: format!("XLSX 读取失败: {e}"),
                        detail: None,
                        violations: vec![],
                    }
                }
            })?;
            let rows = if req.full_scan {
                read_out.rows
            } else {
                read_out
                    .rows
                    .into_iter()
                    .take(PREVIEW_ROW_LIMIT as usize)
                    .collect()
            };
            (read_out.header, prof, Some(preflight), rows)
        }
        DetectedFileKind::UnknownBinary => {
            return Err(InspectFailure {
                exit_code: ExitCode::InvalidInput,
                category: ErrorCategory::InvalidInput,
                summary: "不支持的二进制文件格式（仅支持纯值 XLSX 或 UTF-8 CSV）".to_string(),
                detail: None,
                violations: vec![],
            });
        }
    };

    // 3. 若提供了规则草稿，先严格编译检查；存在未解决冲突立即返回退出码 2 且不保存
    let compiled_contract = if let Some(ref cpath) = req.contract_path {
        let raw = fs::read_to_string(cpath).map_err(|e| InspectFailure {
            exit_code: ExitCode::InvalidInput,
            category: ErrorCategory::InvalidInput,
            summary: format!("读取比较契约文件失败 {}: {e}", cpath.display()),
            detail: None,
            violations: vec![],
        })?;
        let parsed: CompareContract = serde_json::from_str(&raw).map_err(|e| InspectFailure {
            exit_code: ExitCode::InvalidInput,
            category: ErrorCategory::InvalidInput,
            summary: format!("比较契约 JSON 语法错误: {e}"),
            detail: None,
            violations: vec![],
        })?;
        match compile_contract(&parsed) {
            Ok(cc) => Some(cc),
            Err(violations) => {
                let first = violations
                    .first()
                    .map(|v| format!("{} [{}]: {}", v.field_path, v.code, v.message))
                    .unwrap_or_default();
                let detail = serde_json::to_string(&violations).ok();
                return Err(InspectFailure {
                    exit_code: ExitCode::InvalidInput,
                    category: ErrorCategory::InvalidInput,
                    summary: format!(
                        "规则契约存在 {} 项未解决冲突（首项：{first}）",
                        violations.len()
                    ),
                    detail,
                    violations,
                });
            }
        }
    } else {
        None
    };

    // 4. 业务键统计（若显式传入 --keys 则使用 --keys，否则若契约有效则取契约键对应的输入列）
    let effective_key_cols: Vec<String> = if !req.key_columns.is_empty() {
        req.key_columns.clone()
    } else if let Some(ref cc) = compiled_contract {
        resolve_input_key_columns(&header.columns, &cc.contract)
    } else {
        vec![]
    };

    if inspect_cancelled(cancel_flag) {
        return Err(cancelled_inspect());
    }

    let key_statistics = if !effective_key_cols.is_empty() {
        let mut analyzer = KeyUniquenessAnalyzer::new(&header.columns, &effective_key_cols)
            .map_err(|msg| InspectFailure {
                exit_code: ExitCode::InvalidInput,
                category: ErrorCategory::InvalidInput,
                summary: format!("业务键列校验失败: {msg}"),
                detail: None,
                violations: vec![],
            })?;
        for r in &rows_for_eval {
            if inspect_cancelled(cancel_flag) {
                return Err(cancelled_inspect());
            }
            analyzer.push_row(r);
        }
        Some(analyzer.finish(profile.scope.is_full()))
    } else {
        None
    };

    // 5. 若有已编译契约，计算规则影响预演（转换错误、规范化后键合并风险、独立业务断言影响数）
    let rule_impact_preview = if let Some(ref cc) = compiled_contract {
        let compiled_digest = sha256_prefixed(cc.canonical_json.as_bytes());
        let src_to_canon = build_effective_source_mapping(&header.columns, &cc.contract);

        let mut canonical_records = Vec::with_capacity(rows_for_eval.len());
        let mut conversion_error_rows = 0u64;
        let mut first_conversion_error_row = None;
        let mut normalized_key_counts: BTreeMap<String, u64> = BTreeMap::new();

        for row in &rows_for_eval {
            if inspect_cancelled(cancel_flag) {
                return Err(cancelled_inspect());
            }
            let mut fields = BTreeMap::new();
            let mut row_has_conv_err = false;
            for (col_idx, col_name) in header.columns.iter().enumerate() {
                let Some(canon_name) = src_to_canon.get(col_name) else {
                    continue;
                };
                let Some(spec) = cc.field_index.get(canon_name) else {
                    continue;
                };
                let cell = row.cells.get(col_idx);
                match canonicalize_raw_cell(cell, spec) {
                    Ok(cv) => {
                        fields.insert(canon_name.clone(), cv);
                    }
                    Err(_) => {
                        row_has_conv_err = true;
                    }
                }
            }
            if row_has_conv_err {
                conversion_error_rows += 1;
                if first_conversion_error_row.is_none() {
                    first_conversion_error_row = Some(row.logical_row);
                }
            }
            if let Ok(ck) = CompositeKey::build(&cc.contract.business_keys, &fields) {
                *normalized_key_counts.entry(ck.token).or_insert(0) += 1;
            }
            canonical_records.push(CanonicalRecord {
                ordinal: row.logical_row,
                fields,
            });
        }

        let mut key_merge_risk_groups = 0u64;
        let mut key_merge_risk_rows = 0u64;
        for count in normalized_key_counts.values() {
            if *count > 1 {
                key_merge_risk_groups += 1;
                key_merge_risk_rows += *count;
            }
        }

        let side_report = evaluate_side_assertions("preview", &canonical_records, cc);

        // 仅当显式 --save-revision 时才冻结保存到项目数据库，否则旧配置绝对不变
        let saved_revision = if req.save_revision {
            let proj_dir = req.project_dir.as_ref().expect("validated above");
            let (mut store, _) = ProjectStore::open(proj_dir).map_err(|e| InspectFailure {
                exit_code: ExitCode::InvalidInput,
                category: ErrorCategory::InvalidInput,
                summary: format!("打开项目失败: {e}"),
                detail: None,
                violations: vec![],
            })?;
            let draft = store
                .save_profile_draft(
                    None,
                    &req.profile_name,
                    req.profile_id.as_deref(),
                    None,
                    &cc.canonical_json,
                    &req.edit_reason,
                )
                .map_err(|e| InspectFailure {
                    exit_code: ExitCode::ExecutionError,
                    category: ErrorCategory::ExecutionFailed,
                    summary: format!("保存规则草稿失败: {e}"),
                    detail: None,
                    violations: vec![],
                })?;
            let rev = store
                .freeze_profile_revision(&draft.draft_id, req.profile_id.as_deref())
                .map_err(|e| InspectFailure {
                    exit_code: ExitCode::ExecutionError,
                    category: ErrorCategory::ExecutionFailed,
                    summary: format!("冻结规则修订失败: {e}"),
                    detail: None,
                    violations: vec![],
                })?;
            Some(rev)
        } else {
            None
        };

        Some(RuleImpactPreview {
            compiled_digest,
            scope_rows_evaluated: rows_for_eval.len() as u64,
            ignored_fields: cc.contract.ignored_fields.clone(),
            key_merge_risk_groups,
            key_merge_risk_rows,
            conversion_error_rows,
            first_conversion_error_row,
            assertion_failures_total: side_report.failures.len(),
            blocking_assertion_failures: side_report.blocking_failure_count(),
            saved_revision,
        })
    } else {
        None
    };

    Ok(InspectReport {
        detected_kind,
        input_digest,
        scope: profile.scope,
        header,
        profile,
        xlsx_preflight,
        key_statistics,
        rule_impact_preview,
    })
}

fn build_effective_source_mapping(
    headers: &[String],
    contract: &CompareContract,
) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for h in headers {
        if let Some(c) = contract
            .input_mapping
            .get(h)
            .or_else(|| contract.left_mapping.get(h))
            .or_else(|| contract.right_mapping.get(h))
        {
            map.insert(h.clone(), c.clone());
        }
    }
    map
}

fn resolve_input_key_columns(headers: &[String], contract: &CompareContract) -> Vec<String> {
    let mapping = build_effective_source_mapping(headers, contract);
    let mut out = Vec::new();
    for key in &contract.business_keys {
        if let Some((src, _)) = mapping.iter().find(|(_, canon)| *canon == key) {
            out.push(src.clone());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn s0_request() -> InspectRequest {
        InspectRequest {
            input_path: PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../tests/fixtures/synthetic/s0/s0_left.csv"),
            project_dir: None,
            contract_path: None,
            full_scan: true,
            key_columns: Vec::new(),
            save_revision: false,
            profile_id: None,
            profile_name: String::new(),
            edit_reason: String::new(),
            csv_options: Default::default(),
        }
    }

    #[test]
    fn cancelled_inspect_returns_incomplete_without_report() {
        let flag = AtomicBool::new(true);
        let err = run_inspect_with_cancel(&s0_request(), Some(&flag)).unwrap_err();
        assert_eq!(err.exit_code, ExitCode::Incomplete);
        assert_eq!(err.category, ErrorCategory::Cancelled);
        let report = run_inspect(&s0_request()).unwrap();
        assert_eq!(report.scope.scanned_rows(), 10);
    }
}
