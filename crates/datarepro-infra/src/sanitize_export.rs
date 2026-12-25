//! D7-04：脱敏副本本地预览与独立导出（F12 / F15 / F16）。
//!
//! 提供列选择预览、风险说明、两轮复验报告、附件范围控制与独立本地导出。
//! 严格禁止自动外发、禁止宣称已完全匿名、禁止输出映射表与本机绝对路径、禁止覆盖已存在目标。

use std::fs;
use std::path::{Path, PathBuf};

use datarepro_core::candidate_verdict::CandidateVerdictKind;
use datarepro_core::report::ReportBuildOptions;
use datarepro_core::rules::CompareContract;
use datarepro_core::sanitize_copy::SanitizeColumnStats;
use datarepro_core::sanitize_policy::{
    analyze_replace_policy, validate_replace_selection, RemainingSensitivityPreview,
    SanitizePolicyPlan, SanitizeSelectionRejection, TemplateDependencySpec,
};
use datarepro_core::tabular::CsvReadOptions;
use datarepro_core::target::FrozenTarget;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::csv_reader::CsvStreamReader;
use crate::hash::sha256_file_prefixed;
use crate::input_intake::OsSpaceChecker;
use crate::project_store::ProjectStore;
use crate::report_export::{export_run_report, ReportExportFormat};
use crate::sanitize_copy::{audit_delivery_bundle, SanitizeCopyError};
use crate::sanitize_verify::{
    run_sanitized_copy_verify, SanitizeVerifyError, SanitizeVerifyRequest, SanitizeVerifyStatus,
};
use crate::xlsx_reader::read_xlsx_rows;

#[derive(Debug, Error)]
pub enum SanitizeExportError {
    #[error("操作已取消，未写入或覆盖任何文件")]
    Cancelled,
    #[error("无效的文件名前缀: {0}")]
    InvalidStem(String),
    #[error("目标导出文件已存在，拒绝覆盖: {0}")]
    TargetExists(String),
    #[error("字段选择被依赖保护拒绝: {}", format_rejections(.0))]
    SelectionRejected(Vec<SanitizeSelectionRejection>),
    #[error(transparent)]
    Copy(#[from] SanitizeCopyError),
    #[error(transparent)]
    Verify(#[from] SanitizeVerifyError),
    #[error("{0}")]
    Failed(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

fn format_rejections(items: &[SanitizeSelectionRejection]) -> String {
    items
        .iter()
        .map(|r| format!("{}({})：{}", r.column, r.classification, r.reason))
        .collect::<Vec<_>>()
        .join("；")
}

/// 预览列选择与风险说明结果（只读，不修改磁盘）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SanitizePreviewReport {
    pub policy: SanitizePolicyPlan,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection_preview: Option<RemainingSensitivityPreview>,
    #[serde(default)]
    pub rejections: Vec<SanitizeSelectionRejection>,
    pub anonymization_disclaimer: String,
    pub network_transmission_enabled: bool,
}

/// 单轮重放的脱路径公开摘要（不含本机绝对路径）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SanitizeRoundPublicSummary {
    pub round: u8,
    pub workspace_label: String,
    pub verdict: CandidateVerdictKind,
    pub detail: String,
}

/// 导出目录中生成的单个文件描述（仅含相对文件名，不含本机绝对路径）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportedSanitizeFile {
    pub file_name: String,
    pub kind: String,
    pub size_bytes: u64,
    pub sha256: String,
}

/// 脱敏副本导出报告（写入导出目录 JSON 与 CLI/桌面返回，严格不含原值、映射与本机绝对路径）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SanitizeExportReport {
    pub export_id: String,
    pub extension_enabled: bool,
    pub degraded_to_v1_summary: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verify_status: Option<SanitizeVerifyStatus>,
    pub reproducible_copy_ready: bool,
    pub copy_usability_label: String,
    pub attachment_scope: String,
    pub exported_files: Vec<ExportedSanitizeFile>,
    #[serde(default)]
    pub selected_columns: Vec<String>,
    #[serde(default)]
    pub column_stats: Vec<SanitizeColumnStats>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remaining_sensitivity: Option<RemainingSensitivityPreview>,
    #[serde(default)]
    pub rounds: Vec<SanitizeRoundPublicSummary>,
    pub fields_stable: bool,
    pub original_intact: bool,
    #[serde(default)]
    pub diagnostics: Vec<String>,
    pub anonymization_disclaimer: String,
    pub network_transmission_enabled: bool,
    pub claims_full_anonymization: bool,
    pub mapping_exported: bool,
}

/// 导出请求参数。
#[derive(Debug, Clone)]
pub struct SanitizeExportRequest {
    pub project_dir: PathBuf,
    pub run_id: String,
    pub verify_request: SanitizeVerifyRequest,
    pub out_dir: PathBuf,
    pub file_stem: String,
    pub include_sanitized_sample: bool,
    pub extension_enabled: bool,
    pub cancelled: bool,
}

const ANON_DISCLAIMER: &str = "样本替换仅作用于用户显式选中的非关键列，不能证明副本已完全匿名；外发前须人工复核未替换列与剩余敏感类别，本工具禁止自动网络外发。";

/// 只读预览样本列分类、依赖保护和选中列后的剩余敏感类别。
pub fn preview_sanitize_plan(
    sample_path: &Path,
    contract: &CompareContract,
    target: &FrozenTarget,
    template_deps: Option<&TemplateDependencySpec>,
    selected_columns: Option<&[String]>,
    csv_options: &CsvReadOptions,
) -> Result<SanitizePreviewReport, SanitizeExportError> {
    let headers = read_sample_headers(sample_path, csv_options)?;
    let policy = analyze_replace_policy(&headers, contract, target, template_deps);
    let (selection_preview, rejections) = match selected_columns {
        None => (None, Vec::new()),
        Some(cols) => match validate_replace_selection(&policy, cols) {
            Ok(preview) => (Some(preview), Vec::new()),
            Err(errs) => (None, errs),
        },
    };
    Ok(SanitizePreviewReport {
        policy,
        selection_preview,
        rejections,
        anonymization_disclaimer: ANON_DISCLAIMER.into(),
        network_transmission_enabled: false,
    })
}

/// 执行脱敏副本两轮复验并导出到独立本地目录；禁用扩展时退化为不含样本的 V1 默认脱敏摘要。
pub fn export_sanitized_bundle(
    req: &SanitizeExportRequest,
) -> Result<SanitizeExportReport, SanitizeExportError> {
    if req.cancelled {
        return Err(SanitizeExportError::Cancelled);
    }
    validate_file_stem(&req.file_stem)?;

    // 禁用 M4 扩展时退化为 V1 普通默认脱敏摘要（不含样本与原值）
    if !req.extension_enabled {
        let (store, _) = ProjectStore::open(&req.project_dir)
            .map_err(|e| SanitizeExportError::Failed(e.to_string()))?;
        let checker = OsSpaceChecker;
        let v1 = export_run_report(
            &store,
            &req.run_id,
            &req.out_dir,
            Some(&req.file_stem),
            ReportExportFormat::Both,
            &ReportBuildOptions::default(),
            &checker,
        )
        .map_err(|e| {
            let msg = e.to_string();
            if msg.contains("已存在") {
                SanitizeExportError::TargetExists(msg)
            } else {
                SanitizeExportError::Failed(msg)
            }
        })?;

        let mut files = Vec::new();
        for f in &v1.files {
            let meta = fs::metadata(&f.path)?;
            let name = f
                .path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("report")
                .to_string();
            files.push(ExportedSanitizeFile {
                file_name: name,
                kind: format!("v1_summary_{}", f.format),
                size_bytes: meta.len(),
                sha256: f.digest.clone(),
            });
        }
        return Ok(SanitizeExportReport {
            export_id: v1.report_id,
            extension_enabled: false,
            degraded_to_v1_summary: true,
            verify_status: None,
            reproducible_copy_ready: false,
            copy_usability_label: "分享增强扩展已禁用：仅导出 V1 默认脱敏摘要（不含样本与原值）"
                .into(),
            attachment_scope: "v1_summary_only".into(),
            exported_files: files,
            selected_columns: Vec::new(),
            column_stats: Vec::new(),
            remaining_sensitivity: None,
            rounds: Vec::new(),
            fields_stable: false,
            original_intact: true,
            diagnostics: vec!["M4 样本替换扩展未启用，已退化为 V1 默认脱敏摘要导出".into()],
            anonymization_disclaimer: ANON_DISCLAIMER.into(),
            network_transmission_enabled: false,
            claims_full_anonymization: false,
            mapping_exported: false,
        });
    }

    // 启用 M4 扩展：先检查目标导出文件均不存在，避免任何覆盖
    let ext = req
        .verify_request
        .original_path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_else(|| "csv".into());
    let summary_json_path = req
        .out_dir
        .join(format!("{}_sanitize_report.json", req.file_stem));
    let sample_dest_path = req
        .out_dir
        .join(format!("{}_sanitized.{ext}", req.file_stem));

    if summary_json_path.exists() {
        return Err(SanitizeExportError::TargetExists(
            summary_json_path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("summary")
                .to_string(),
        ));
    }
    if req.include_sanitized_sample && sample_dest_path.exists() {
        return Err(SanitizeExportError::TargetExists(
            sample_dest_path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("sample")
                .to_string(),
        ));
    }

    // 1. 执行 D7-01 / D7-02 / D7-03 完整流程（策略拦截 -> 替换重建 -> 双全新工作区两轮复验）
    let bundle = run_sanitized_copy_verify(&req.verify_request)?;
    let report = &bundle.report;
    let export_id = format!("san_{}", uuid::Uuid::new_v4().simple());

    // 2. 准备独立导出目录（先写临时缓冲或精准追踪本次新建文件，审计失败立即回滚）
    fs::create_dir_all(&req.out_dir)?;
    let mut created_paths = Vec::new();
    let mut exported_files = Vec::new();

    // 仅当两轮重放稳定命中且用户明确请求附带样本时，才输出可复现副本附件
    let copy_exported = req.include_sanitized_sample && report.registered_valid_copy;
    if copy_exported {
        fs::copy(&report.copy.output_path, &sample_dest_path)?;
        created_paths.push(sample_dest_path.clone());
        let meta = fs::metadata(&sample_dest_path)?;
        let sha = sha256_file_prefixed(&sample_dest_path).map_err(SanitizeExportError::Failed)?;
        exported_files.push(ExportedSanitizeFile {
            file_name: sample_dest_path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("sanitized")
                .to_string(),
            kind: format!("sanitized_copy_{ext}"),
            size_bytes: meta.len(),
            sha256: sha,
        });
    }

    let copy_usability_label = match report.status {
        SanitizeVerifyStatus::ValidReproducibleCopy => {
            if copy_exported {
                "可重放有效副本（两轮全新工作区重放稳定命中，已随本次独立导出）".into()
            } else {
                "可重放有效副本（两轮稳定命中；本次仅导出无样本摘要报告）".into()
            }
        }
        SanitizeVerifyStatus::TargetNotReproduced => {
            "不可用副本（替换后目标不再复现，已禁止作为可复现副本导出，原样本保持不变）".into()
        }
        SanitizeVerifyStatus::ExecutionOrTimeoutFailed => {
            "不可用副本（替换后执行异常或超时，已禁止作为可复现副本导出，原样本保持不变）".into()
        }
        SanitizeVerifyStatus::DriftedAcrossRounds => {
            "不可用副本（两轮重放出现漂移，已禁止作为可复现副本导出，原样本保持不变）".into()
        }
    };

    let attachment_scope = if copy_exported {
        "sanitized_copy_and_summary".into()
    } else {
        "summary_only".into()
    };

    let rounds: Vec<SanitizeRoundPublicSummary> = report
        .rounds
        .iter()
        .map(|r| SanitizeRoundPublicSummary {
            round: r.round,
            workspace_label: format!("isolated-round-{}", r.round),
            verdict: r.verdict,
            detail: strip_path_fragments(&r.detail),
        })
        .collect();

    let diagnostics: Vec<String> = report
        .diagnostics
        .iter()
        .map(|d| strip_path_fragments(d))
        .collect();

    let mut export_report = SanitizeExportReport {
        export_id,
        extension_enabled: true,
        degraded_to_v1_summary: false,
        verify_status: Some(report.status),
        reproducible_copy_ready: report.registered_valid_copy,
        copy_usability_label,
        attachment_scope,
        exported_files: exported_files.clone(),
        selected_columns: report.copy.selected_columns.clone(),
        column_stats: report.copy.column_stats.clone(),
        remaining_sensitivity: Some(report.copy.remaining_sensitivity.clone()),
        rounds,
        fields_stable: report.fields_stable,
        original_intact: report.original_intact,
        diagnostics,
        anonymization_disclaimer: ANON_DISCLAIMER.into(),
        network_transmission_enabled: false,
        claims_full_anonymization: false,
        mapping_exported: false,
    };

    let summary_bytes = serde_json::to_vec_pretty(&export_report)?;
    let summary_text = String::from_utf8_lossy(&summary_bytes);
    if contains_absolute_path(&summary_text) {
        rollback_files(&created_paths);
        return Err(SanitizeExportError::Failed(
            "导出摘要检测到本机绝对路径，已阻止输出".into(),
        ));
    }

    fs::write(&summary_json_path, &summary_bytes)?;
    created_paths.push(summary_json_path.clone());

    // 3. 发布前防泄漏审计（仅扫本次新建文件与交付目录中无映射/原文）
    if let Err(err) = audit_delivery_bundle(&req.out_dir, bundle.replaced_originals()) {
        rollback_files(&created_paths);
        return Err(SanitizeExportError::Copy(err));
    }

    let summary_meta = fs::metadata(&summary_json_path)?;
    let summary_sha =
        sha256_file_prefixed(&summary_json_path).map_err(SanitizeExportError::Failed)?;
    export_report.exported_files.push(ExportedSanitizeFile {
        file_name: summary_json_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("sanitize_report.json")
            .to_string(),
        kind: "sanitize_verify_report_json".into(),
        size_bytes: summary_meta.len(),
        sha256: summary_sha,
    });

    Ok(export_report)
}

fn read_sample_headers(
    path: &Path,
    csv_options: &CsvReadOptions,
) -> Result<Vec<String>, SanitizeExportError> {
    if !path.is_file() {
        return Err(SanitizeExportError::Failed(format!(
            "样本文件不存在: {}",
            path.display()
        )));
    }
    let is_xlsx = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.eq_ignore_ascii_case("xlsx"))
        .unwrap_or(false);
    if is_xlsx {
        let parsed =
            read_xlsx_rows(path, None).map_err(|e| SanitizeExportError::Failed(e.to_string()))?;
        Ok(parsed.header.columns)
    } else {
        let reader = CsvStreamReader::open_path(path, csv_options.clone())
            .map_err(|e| SanitizeExportError::Failed(e.to_string()))?;
        Ok(reader.header().columns.clone())
    }
}

fn validate_file_stem(stem: &str) -> Result<(), SanitizeExportError> {
    if stem.is_empty()
        || stem.len() > 80
        || !stem
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
    {
        return Err(SanitizeExportError::InvalidStem(stem.to_string()));
    }
    Ok(())
}

fn rollback_files(paths: &[PathBuf]) {
    for p in paths {
        let _ = fs::remove_file(p);
    }
}

fn strip_path_fragments(text: &str) -> String {
    if contains_absolute_path(text) {
        "执行诊断已脱去本机路径".into()
    } else {
        text.to_string()
    }
}

fn contains_absolute_path(text: &str) -> bool {
    let bytes = text.as_bytes();
    for i in 0..bytes.len().saturating_sub(2) {
        if bytes[i].is_ascii_alphabetic()
            && bytes[i + 1] == b':'
            && (bytes[i + 2] == b'\\' || bytes[i + 2] == b'/')
        {
            return true;
        }
    }
    text.contains("\\\\")
        || text.contains("/Users/")
        || text.contains("/home/")
        || text.contains("/tmp/")
}
