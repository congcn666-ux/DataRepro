//! D7-03：在脱敏副本上以原冻结配置于两份全新工作区重放两轮并重新验证目标（F12 / F10，覆盖 F12-T03）。
//!
//! 仅当两轮均命中同一组合目标、两轮差异签名一致且原样本未变化时，才允许登记有效副本。
//! 替换导致不再复现、超时/异常或第二轮漂移时均拒绝登记，保留完整诊断与未变动的原样本。

use std::fs;
use std::path::{Path, PathBuf};

use datarepro_core::candidate_verdict::CandidateVerdictKind;
use datarepro_core::project::{ProjectMode, RetentionPolicy};
use datarepro_core::row_recheck::{decide_stability, ReplayObservation, StabilityKind};
use datarepro_core::rules::CompareContract;
use datarepro_core::sanitize_policy::TemplateDependencySpec;
use datarepro_core::tabular::CsvReadOptions;
use datarepro_core::target::FrozenTarget;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::adapter_registry::AdapterRef;
use crate::candidate_verdict::judge_run_target;
use crate::diff_store::DiffStore;
use crate::dual_compare::{run_dual_import_compare, DualImportCompareRequest};
use crate::hash::sha256_file_prefixed;
use crate::project_store::ProjectStore;
use crate::sanitize_copy::{
    build_sanitized_copy, SanitizeCopyError, SanitizeCopyReport, SanitizeCopyRequest,
};

#[derive(Debug, Error)]
pub enum SanitizeVerifyError {
    #[error(transparent)]
    Copy(#[from] SanitizeCopyError),
    #[error("{0}")]
    Failed(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

/// 副本两轮独立复验状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SanitizeVerifyStatus {
    /// 两轮全新工作区重放均命中且字段签名稳定，允许登记为可复现副本。
    ValidReproducibleCopy,
    /// 替换导致目标不再复现（Miss），不得登记有效副本，建议缩小替换范围。
    TargetNotReproduced,
    /// 替换导致执行异常、提交失败或超时（Unknown），不得登记有效副本。
    ExecutionOrTimeoutFailed,
    /// 两轮间出现漂移（第一轮命中但第二轮未命中/未知或差异字段变化），不得登记有效副本。
    DriftedAcrossRounds,
}

/// 单轮全新工作区重放记录。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SanitizeReplayRound {
    pub round: u8,
    pub workspace_project_dir: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    pub verdict: CandidateVerdictKind,
    pub detail: String,
}

/// 脱敏副本生成并两轮重放复验请求。
#[derive(Debug, Clone)]
pub struct SanitizeVerifyRequest {
    pub original_path: PathBuf,
    pub sanitized_output_path: PathBuf,
    pub seed_path: PathBuf,
    pub left_adapter: AdapterRef,
    pub right_adapter: AdapterRef,
    pub contract: CompareContract,
    /// 可选：原运行已冻结规则的原始规范 JSON；提供时直接写出以保证两轮重放与原运行 `profile_digest` 逐字节一致。
    pub frozen_contract_json: Option<String>,
    pub target: FrozenTarget,
    pub template_deps: Option<TemplateDependencySpec>,
    pub selected_columns: Vec<String>,
    pub verify_work_root: PathBuf,
    pub timeout_ms: u64,
    pub csv_options: CsvReadOptions,
}

/// 脱敏副本两轮独立复验报告（不含任何原值或映射明细）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SanitizeVerifyReport {
    pub copy: SanitizeCopyReport,
    pub status: SanitizeVerifyStatus,
    pub registered_valid_copy: bool,
    pub rounds: Vec<SanitizeReplayRound>,
    pub fields_stable: bool,
    pub diagnostics: Vec<String>,
    pub original_intact: bool,
    pub original_digest_after: String,
}

/// 复验产物包：对外暴露无敏感原值的 `report`，内存中保留防泄漏审计原文。
#[derive(Debug)]
pub struct SanitizeVerifyBundle {
    pub report: SanitizeVerifyReport,
    replaced_originals_in_memory: Vec<String>,
}

impl SanitizeVerifyBundle {
    pub fn replaced_originals(&self) -> &[String] {
        &self.replaced_originals_in_memory
    }
}

/// 生成脱敏副本后，以原冻结配置在两份全新隔离工作区重放两轮并比对原组合目标。
pub fn run_sanitized_copy_verify(
    req: &SanitizeVerifyRequest,
) -> Result<SanitizeVerifyBundle, SanitizeVerifyError> {
    if !req.seed_path.is_file() {
        return Err(SanitizeVerifyError::Failed(format!(
            "种子文件不存在: {}",
            req.seed_path.display()
        )));
    }

    // 1. 生成纯数据脱敏副本（内置 D7-01 保护拦截 + D7-02 一致替换、重读与原件摘要校验）
    let built = build_sanitized_copy(&SanitizeCopyRequest {
        original_path: req.original_path.clone(),
        output_path: req.sanitized_output_path.clone(),
        contract: req.contract.clone(),
        target: req.target.clone(),
        template_deps: req.template_deps.clone(),
        selected_columns: req.selected_columns.clone(),
        csv_options: req.csv_options.clone(),
    })?;

    fs::create_dir_all(&req.verify_work_root)?;
    let contract_file = req.verify_work_root.join("frozen_contract.json");
    if let Some(raw) = &req.frozen_contract_json {
        fs::write(&contract_file, raw.as_bytes())?;
    } else {
        fs::write(&contract_file, serde_json::to_vec_pretty(&req.contract)?)?;
    }

    // 2. 在两份全新独立隔离项目/工作区中分别执行两轮完整重放（绕过一切缓存）
    let (round1, sig1) = execute_isolated_round(req, &contract_file, &built.report.output_path, 1)?;
    let (round2, sig2) = execute_isolated_round(req, &contract_file, &built.report.output_path, 2)?;

    let fields_stable = match (&sig1, &sig2) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    };

    let stability = decide_stability(&ReplayObservation {
        first: round1.verdict,
        second: round2.verdict,
        fields_stable,
    });

    let original_digest_after =
        sha256_file_prefixed(&req.original_path).map_err(SanitizeVerifyError::Failed)?;
    let original_intact = original_digest_after == built.report.original_digest;

    let mut diagnostics = Vec::new();
    let status = if !original_intact {
        diagnostics.push("复验后原样本摘要发生变化，拒绝登记有效副本".into());
        SanitizeVerifyStatus::ExecutionOrTimeoutFailed
    } else if stability.kind == StabilityKind::Stable && stability.stable_case_allowed {
        SanitizeVerifyStatus::ValidReproducibleCopy
    } else if round1.verdict == CandidateVerdictKind::Unknown
        && round2.verdict == CandidateVerdictKind::Unknown
    {
        diagnostics.push(format!("第 1 轮重放异常/超时：{}", round1.detail));
        diagnostics.push(format!("第 2 轮重放异常/超时：{}", round2.detail));
        diagnostics.push("已保留原样本及诊断信息，不能将副本登记为可复现副本".into());
        SanitizeVerifyStatus::ExecutionOrTimeoutFailed
    } else if round1.verdict == CandidateVerdictKind::Miss
        && round2.verdict == CandidateVerdictKind::Miss
    {
        diagnostics
            .push("替换字段后两轮重放均未命中原组合目标，提示缩小替换列范围并保留原样本".into());
        SanitizeVerifyStatus::TargetNotReproduced
    } else if round1.verdict == CandidateVerdictKind::Unknown
        || round2.verdict == CandidateVerdictKind::Unknown
    {
        diagnostics.push(format!(
            "两轮重放中出现执行异常/超时或漂移（第 1 轮={:?}，第 2 轮={:?}）：{} / {}",
            round1.verdict, round2.verdict, round1.detail, round2.detail
        ));
        if round1.verdict == CandidateVerdictKind::Hit {
            SanitizeVerifyStatus::DriftedAcrossRounds
        } else {
            SanitizeVerifyStatus::ExecutionOrTimeoutFailed
        }
    } else {
        diagnostics.push(format!(
            "两轮重放结果不一致或字段漂移（第 1 轮={:?}，第 2 轮={:?}，字段稳定={}）：{}",
            round1.verdict, round2.verdict, fields_stable, stability.reason
        ));
        SanitizeVerifyStatus::DriftedAcrossRounds
    };

    let registered_valid_copy = status == SanitizeVerifyStatus::ValidReproducibleCopy
        && original_intact
        && stability.stable_case_allowed;

    let originals = built.replaced_originals().to_vec();
    Ok(SanitizeVerifyBundle {
        report: SanitizeVerifyReport {
            copy: built.report,
            status,
            registered_valid_copy,
            rounds: vec![round1, round2],
            fields_stable,
            diagnostics,
            original_intact,
            original_digest_after,
        },
        replaced_originals_in_memory: originals,
    })
}

/// 对原样本独立执行一次原目标复验（用于在副本失败后验证原样本依然可复现）。
pub fn reverify_original_sample(
    req: &SanitizeVerifyRequest,
    work_dir: &Path,
) -> Result<SanitizeReplayRound, SanitizeVerifyError> {
    fs::create_dir_all(work_dir)?;
    let contract_file = work_dir.join("frozen_contract.json");
    if let Some(raw) = &req.frozen_contract_json {
        fs::write(&contract_file, raw.as_bytes())?;
    } else {
        fs::write(&contract_file, serde_json::to_vec_pretty(&req.contract)?)?;
    }
    let proj_dir = work_dir.join("original-reverify-proj");
    let (mut store, _) = ProjectStore::create(
        &proj_dir,
        "sanitize-original-reverify",
        ProjectMode::DualImport,
        RetentionPolicy::WorkSession,
    )
    .map_err(|e| SanitizeVerifyError::Failed(e.to_string()))?;
    let frozen_ref = freeze_in_store(&mut store, req.frozen_contract_json.as_deref())?;
    drop(store);
    let (round, _) = run_single_replay(
        &proj_dir,
        &req.original_path,
        &req.seed_path,
        &req.left_adapter,
        &req.right_adapter,
        if frozen_ref.is_some() {
            None
        } else {
            Some(&contract_file)
        },
        frozen_ref,
        &req.target,
        req.timeout_ms,
        0,
    );
    Ok(round)
}

fn execute_isolated_round(
    req: &SanitizeVerifyRequest,
    contract_file: &Path,
    sanitized_path: &Path,
    round: u8,
) -> Result<(SanitizeReplayRound, Option<Vec<String>>), SanitizeVerifyError> {
    let nonce = uuid::Uuid::new_v4().simple();
    let proj_dir = req.verify_work_root.join(format!("round-{round}-{nonce}"));
    let (mut store, _) = ProjectStore::create(
        &proj_dir,
        &format!("sanitize-verify-r{round}"),
        ProjectMode::DualImport,
        RetentionPolicy::WorkSession,
    )
    .map_err(|e| SanitizeVerifyError::Failed(e.to_string()))?;
    let frozen_ref = freeze_in_store(&mut store, req.frozen_contract_json.as_deref())?;
    drop(store);

    Ok(run_single_replay(
        &proj_dir,
        sanitized_path,
        &req.seed_path,
        &req.left_adapter,
        &req.right_adapter,
        if frozen_ref.is_some() {
            None
        } else {
            Some(contract_file)
        },
        frozen_ref,
        &req.target,
        req.timeout_ms,
        round,
    ))
}

fn freeze_in_store(
    store: &mut ProjectStore,
    raw_json: Option<&str>,
) -> Result<Option<(String, u32)>, SanitizeVerifyError> {
    let Some(raw) = raw_json else {
        return Ok(None);
    };
    let draft = store
        .save_profile_draft(
            None,
            "frozen-sanitize-verify",
            None,
            None,
            raw,
            "脱敏副本复验",
        )
        .map_err(|e| SanitizeVerifyError::Failed(e.to_string()))?;
    let rev = store
        .freeze_profile_revision(&draft.draft_id, None)
        .map_err(|e| SanitizeVerifyError::Failed(e.to_string()))?;
    Ok(Some((rev.profile_id, rev.revision)))
}

#[allow(clippy::too_many_arguments)]
fn run_single_replay(
    proj_dir: &Path,
    input_path: &Path,
    seed_path: &Path,
    left_adapter: &AdapterRef,
    right_adapter: &AdapterRef,
    contract_file: Option<&Path>,
    frozen_profile: Option<(String, u32)>,
    target: &FrozenTarget,
    timeout_ms: u64,
    round: u8,
) -> (SanitizeReplayRound, Option<Vec<String>>) {
    let (profile_id, profile_revision) = match frozen_profile {
        Some((pid, rev)) => (Some(pid), Some(rev)),
        None => (None, None),
    };
    let cmp = run_dual_import_compare(&DualImportCompareRequest {
        project_dir: proj_dir.to_path_buf(),
        input_path: input_path.to_path_buf(),
        seed_path: seed_path.to_path_buf(),
        left_adapter: left_adapter.clone(),
        right_adapter: right_adapter.clone(),
        contract_path: contract_file.map(Path::to_path_buf),
        profile_id,
        profile_revision,
        baseline_label: "baseline-A".into(),
        candidate_label: "candidate-B".into(),
        request_reduce: false,
        timeout_ms,
    });

    match cmp {
        Err(fail) => (
            SanitizeReplayRound {
                round,
                workspace_project_dir: proj_dir.to_path_buf(),
                run_id: None,
                verdict: CandidateVerdictKind::Unknown,
                detail: fail.summary,
            },
            None,
        ),
        Ok(res) => {
            let run_id = res.manifest.run_id.clone();
            match judge_run_target(proj_dir, &run_id, target) {
                Ok(verdict) => {
                    let sig = diff_signature(proj_dir, &run_id).ok();
                    (
                        SanitizeReplayRound {
                            round,
                            workspace_project_dir: proj_dir.to_path_buf(),
                            run_id: Some(run_id),
                            verdict: verdict.kind,
                            detail: verdict.reason,
                        },
                        sig,
                    )
                }
                Err(err) => (
                    SanitizeReplayRound {
                        round,
                        workspace_project_dir: proj_dir.to_path_buf(),
                        run_id: Some(run_id),
                        verdict: CandidateVerdictKind::Unknown,
                        detail: err.to_string(),
                    },
                    None,
                ),
            }
        }
    }
}

fn diff_signature(project_dir: &Path, run_id: &str) -> Result<Vec<String>, String> {
    let diffs_db = project_dir.join("runs").join(run_id).join("diffs.sqlite");
    if !diffs_db.is_file() {
        return Ok(Vec::new());
    }
    let mut items = DiffStore::open(&diffs_db)
        .map_err(|e| e.to_string())?
        .list_all_diff_items(run_id)
        .map_err(|e| e.to_string())?;
    items.sort_by_key(signature_key);
    Ok(items.iter().map(signature_key).collect())
}

fn signature_key(item: &datarepro_core::diff::DiffItem) -> String {
    format!(
        "{:?}|{}|{}|{}|{}",
        item.kind,
        item.key_token,
        item.field.as_deref().unwrap_or(""),
        item.left_canonical_value.as_deref().unwrap_or(""),
        item.right_canonical_value.as_deref().unwrap_or("")
    )
}
