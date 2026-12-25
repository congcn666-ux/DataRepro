//! 公开目标选择与约简入口（D4-11）。
//!
//! 按已完成运行冻结组合目标。无重放入口的快照运行拒绝约简。
//! 预算耗尽返回不完整结论。事件流写入阶段、运行 ID、序号，并以终态结束。

use std::fs;
use std::path::{Path, PathBuf};

use datarepro_core::contract::RunEvent;
use datarepro_core::lifecycle::RunStatus;
use datarepro_core::prescreen::{PrescreenRecord, ReduceStrategy};
use datarepro_core::project::ProjectMode;
use datarepro_core::reduce_budget::{ReduceBudget, ReduceStopReason};
use datarepro_core::reduce_events::{
    best_payload, budget_payload, candidate_payload, ReduceEventKind, ReduceEventLog,
};
use datarepro_core::tabular::CsvReadOptions;
use datarepro_core::target::FrozenTarget;
use datarepro_core::ExitCode;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::adapter_registry::AdapterRef;
use crate::baseline_check::BaselineCheckRequest;
use crate::compare_service::CompareManifest;
use crate::project_store::ProjectStore;
use crate::reduce_recover::append_event;
use crate::reduce_verify::{run_reduce_verify, ReduceVerifyReport, ReduceVerifyRequest};
use crate::target_store::{freeze_run_target, load_run_target};

#[derive(Debug, Error)]
pub enum PublicReduceError {
    #[error("{summary}")]
    Rejected {
        exit_code: ExitCode,
        summary: String,
    },
    #[error("{0}")]
    Failed(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

impl PublicReduceError {
    pub fn exit_code(&self) -> ExitCode {
        match self {
            Self::Rejected { exit_code, .. } => *exit_code,
            Self::Failed(_) | Self::Io(_) | Self::Json(_) => ExitCode::ExecutionError,
        }
    }
}

/// 公开约简请求。
#[derive(Debug, Clone)]
pub struct PublicReduceRequest {
    pub project_dir: PathBuf,
    pub parent_run_id: String,
    pub diff_ids: Vec<String>,
    pub original_path: PathBuf,
    pub seed_path: PathBuf,
    pub left_adapter: AdapterRef,
    pub right_adapter: AdapterRef,
    pub budget: ReduceBudget,
    pub strategy: String,
    pub work_dir: PathBuf,
    pub cache_enabled: bool,
}

/// 公开约简结果。完整案例给出行数、核验状态和样本位置。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PublicReduceReport {
    pub parent_run_id: String,
    pub run_id: String,
    pub strategy: ReduceStrategy,
    pub prescreen: PrescreenRecord,
    pub row_count: usize,
    pub verification_status: String,
    pub sample_path: PathBuf,
    pub sample_digest: String,
    pub stop_reason: ReduceStopReason,
    pub success: bool,
    pub exit_code: i32,
    pub cache_enabled: bool,
    pub search_judgments: u64,
    pub search_cache_hits: u64,
    pub search_process_launches: u64,
    pub verdict_hits: u64,
    pub verdict_misses: u64,
    pub verdict_unknowns: u64,
    pub origin_rows: Vec<u64>,
    pub minimality: Option<String>,
    pub stability: Option<String>,
    pub events: Vec<RunEvent>,
}

/// 按已完成运行冻结组合目标。
pub fn select_run_target(
    project_dir: &Path,
    run_id: &str,
    diff_ids: &[String],
) -> Result<FrozenTarget, PublicReduceError> {
    if diff_ids.is_empty() {
        return Err(reject("目标选择需要至少一个 --diff-id"));
    }
    let manifest = load_manifest(project_dir, run_id)?;
    ensure_replayable(project_dir, &manifest)?;
    freeze_run_target(project_dir, run_id, diff_ids).map_err(|err| reject(err.to_string()))
}

/// 从已完成双导入运行执行公开约简。
pub fn run_public_reduce(
    req: &PublicReduceRequest,
) -> Result<PublicReduceReport, PublicReduceError> {
    let Some(strategy) = ReduceStrategy::parse(&req.strategy) else {
        return Err(reject(format!(
            "不支持的约简策略 `{}`，仅支持 chunk、rowwise 或 prescreen_chunk",
            req.strategy
        )));
    };
    if !req.original_path.is_file() {
        return Err(reject(format!(
            "原始输入不存在: {}",
            req.original_path.display()
        )));
    }
    if !req.seed_path.is_file() {
        return Err(reject(format!(
            "种子文件不存在: {}",
            req.seed_path.display()
        )));
    }

    let manifest = load_manifest(&req.project_dir, &req.parent_run_id)?;
    ensure_replayable(&req.project_dir, &manifest)?;

    let target = if req.diff_ids.is_empty() {
        load_run_target(&req.project_dir, &req.parent_run_id)
            .map_err(|err| reject(err.to_string()))?
    } else {
        freeze_run_target(&req.project_dir, &req.parent_run_id, &req.diff_ids)
            .map_err(|err| reject(err.to_string()))?
    };

    let work_dir = if req.work_dir.is_absolute() {
        req.work_dir.clone()
    } else {
        std::env::current_dir()?.join(&req.work_dir)
    };
    fs::create_dir_all(&work_dir)?;
    let run_id = format!("run_reduce_{}", uuid::Uuid::new_v4().simple());
    let mut log = ReduceEventLog::new(&run_id, req.budget.max_candidates);
    let events_path = work_dir.join("events.jsonl");
    record(
        &mut log,
        &events_path,
        ReduceEventKind::Budget,
        budget_payload(req.budget.max_candidates, req.budget.total_budget_ms),
    )?;

    let verify = run_reduce_verify(&ReduceVerifyRequest {
        baseline: BaselineCheckRequest {
            project_dir: req.project_dir.clone(),
            original_path: req.original_path.clone(),
            seed_path: req.seed_path.clone(),
            left_adapter: req.left_adapter.clone(),
            right_adapter: req.right_adapter.clone(),
            contract_path: None,
            profile_id: Some(manifest.profile_id.clone()),
            profile_revision: Some(manifest.profile_revision),
            target,
            reuse_run_id: Some(req.parent_run_id.clone()),
            work_dir: work_dir.clone(),
            timeout_ms: req.budget.side_timeout_ms,
            csv_options: CsvReadOptions::default(),
        },
        budget: req.budget,
        cache_enabled: req.cache_enabled,
        strategy,
    })
    .map_err(|err| PublicReduceError::Failed(err.to_string()))?;

    emit_verify_events(&mut log, &events_path, &verify, req.budget.max_candidates)?;

    let success = verify.success;
    let exit = if success {
        ExitCode::Ok
    } else {
        ExitCode::Incomplete
    };
    let verification_status = if success {
        "verified".into()
    } else if verify.stop_reason != ReduceStopReason::SearchFinished {
        "budget_exhausted".into()
    } else {
        "unverified".into()
    };
    record(
        &mut log,
        &events_path,
        ReduceEventKind::Terminal,
        serde_json::json!({
            "ok": success,
            "exit_code": exit.as_i32(),
            "row_count": verify.mapping.len(),
            "verification_status": verification_status,
            "sample_path": verify.product_path,
            "stop_reason": verify.stop_reason,
        }),
    )?;

    Ok(PublicReduceReport {
        parent_run_id: req.parent_run_id.clone(),
        run_id,
        strategy: verify.strategy,
        prescreen: verify.prescreen,
        row_count: verify.mapping.len(),
        verification_status,
        sample_path: verify.product_path,
        sample_digest: verify.product_digest,
        stop_reason: verify.stop_reason,
        success,
        exit_code: exit.as_i32(),
        cache_enabled: verify.cache_enabled,
        search_judgments: verify.search_judgments,
        search_cache_hits: verify.search_cache_hits,
        search_process_launches: verify.search_process_launches,
        verdict_hits: verify.verdict_hits,
        verdict_misses: verify.verdict_misses,
        verdict_unknowns: verify.verdict_unknowns,
        origin_rows: verify
            .mapping
            .iter()
            .map(|row| row.origin_logical_row)
            .collect(),
        minimality: verify
            .recheck
            .as_ref()
            .map(|recheck| format!("{:?}", recheck.minimality).to_lowercase()),
        stability: verify
            .stability
            .as_ref()
            .map(|stability| format!("{:?}", stability.kind).to_lowercase()),
        events: log.events().to_vec(),
    })
}

fn emit_verify_events(
    log: &mut ReduceEventLog,
    events_path: &Path,
    verify: &ReduceVerifyReport,
    max_candidates: u64,
) -> Result<(), PublicReduceError> {
    let mut best = Vec::new();
    for trial in &verify.search_trials {
        record(
            log,
            events_path,
            ReduceEventKind::Candidate,
            candidate_payload(&trial.rows, trial.verdict),
        )?;
        if trial.accepted {
            best = trial.rows.clone();
            record(
                log,
                events_path,
                ReduceEventKind::BestUpdated,
                best_payload(&best),
            )?;
        }
    }
    if best.is_empty() {
        record(
            log,
            events_path,
            ReduceEventKind::BestUpdated,
            best_payload(&verify.search_best_rows),
        )?;
    }
    record(
        log,
        events_path,
        ReduceEventKind::Budget,
        budget_payload(
            max_candidates.saturating_sub(verify.search_judgments),
            verify.checkpoint.remaining_ms,
        ),
    )?;
    Ok(())
}

fn record(
    log: &mut ReduceEventLog,
    path: &Path,
    kind: ReduceEventKind,
    payload: serde_json::Value,
) -> Result<(), PublicReduceError> {
    let event = log.append(kind, payload);
    append_event(path, &event).map_err(|err| PublicReduceError::Failed(err.to_string()))
}

fn load_manifest(project_dir: &Path, run_id: &str) -> Result<CompareManifest, PublicReduceError> {
    let path = project_dir
        .join("runs")
        .join(run_id)
        .join("compare_manifest.json");
    if !path.is_file() {
        return Err(reject("运行尚未完成比较，不能约简"));
    }
    Ok(serde_json::from_slice(&fs::read(path)?)?)
}

fn ensure_replayable(
    project_dir: &Path,
    manifest: &CompareManifest,
) -> Result<(), PublicReduceError> {
    let (_, meta) = ProjectStore::open(project_dir)
        .map_err(|err| PublicReduceError::Failed(err.to_string()))?;
    if meta.mode != ProjectMode::DualImport || manifest.mode != ProjectMode::DualImport.as_str() {
        return Err(reject("无重放入口，快照运行不能约简"));
    }
    if manifest.status != RunStatus::Completed || manifest.summary.is_none() {
        return Err(reject("运行尚未完成比较，不能约简"));
    }
    if !manifest.reduction_allowed {
        return Err(reject(
            manifest
                .reduction_disabled_reason
                .clone()
                .unwrap_or_else(|| "当前运行没有可重放的导入入口".into()),
        ));
    }
    Ok(())
}

fn reject(summary: impl Into<String>) -> PublicReduceError {
    PublicReduceError::Rejected {
        exit_code: ExitCode::InvalidInput,
        summary: summary.into(),
    }
}
