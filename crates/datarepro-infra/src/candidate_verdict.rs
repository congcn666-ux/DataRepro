//! 把一次双导入运行判定为命中、未命中或未知。

use std::fs;
use std::path::Path;

use datarepro_core::candidate_verdict::{
    judge_candidate, CandidateObservation, CandidateVerdict, SideRunStatus,
};
use datarepro_core::contract::CommitStatus;
use datarepro_core::lifecycle::RunStatus;
use datarepro_core::target::{FrozenTarget, TargetBinding};
use thiserror::Error;

use crate::compare_service::CompareManifest;
use crate::diff_store::DiffStore;
use crate::project_store::ProjectStore;
use crate::target_store::load_run_target;

#[derive(Debug, Error)]
pub enum CandidateJudgeError {
    #[error("运行清单不存在，不能判定候选")]
    RunMissing,
    #[error("{0}")]
    Store(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

/// 读取已结束运行，按冻结目标给出三态结论。失败运行不会被当成未命中。
pub fn judge_run_target(
    project_dir: &Path,
    run_id: &str,
    target: &FrozenTarget,
) -> Result<CandidateVerdict, CandidateJudgeError> {
    let manifest_path = project_dir
        .join("runs")
        .join(run_id)
        .join("compare_manifest.json");
    if !manifest_path.is_file() {
        return Err(CandidateJudgeError::RunMissing);
    }
    let manifest: CompareManifest = serde_json::from_str(&fs::read_to_string(&manifest_path)?)?;
    let (project, _) =
        ProjectStore::open(project_dir).map_err(|e| CandidateJudgeError::Store(e.to_string()))?;
    let run = project
        .get_frozen_run(run_id)
        .map_err(|e| CandidateJudgeError::Store(e.to_string()))?;
    let binding = TargetBinding {
        profile_digest: manifest.profile_digest.clone(),
        seed_digest: run.seed_digest.unwrap_or_else(|| "none".into()),
    };
    let left = side_status(
        &manifest,
        "left",
        manifest.left_commit_status,
        manifest.left_snapshot.is_some(),
    );
    let right = side_status(
        &manifest,
        "right",
        manifest.right_commit_status,
        manifest.right_snapshot.is_some(),
    );
    let diffs = if matches!(left, SideRunStatus::Valid) && matches!(right, SideRunStatus::Valid) {
        let diffs_db = project_dir.join("runs").join(run_id).join("diffs.sqlite");
        DiffStore::open(&diffs_db)
            .map_err(|e| CandidateJudgeError::Store(e.to_string()))?
            .list_all_diff_items(run_id)
            .map_err(|e| CandidateJudgeError::Store(e.to_string()))?
    } else {
        Vec::new()
    };
    Ok(judge_candidate(
        target,
        &CandidateObservation {
            left,
            right,
            diffs: &diffs,
            binding,
            drifted: false,
        },
    ))
}

/// 使用该运行目录中已冻结的目标做三态判定。
pub fn judge_frozen_run_target(
    project_dir: &Path,
    run_id: &str,
) -> Result<CandidateVerdict, CandidateJudgeError> {
    let target = load_run_target(project_dir, run_id)
        .map_err(|e| CandidateJudgeError::Store(e.to_string()))?;
    judge_run_target(project_dir, run_id, &target)
}

fn side_status(
    manifest: &CompareManifest,
    side: &str,
    commit: CommitStatus,
    has_snapshot: bool,
) -> SideRunStatus {
    if has_snapshot && commit == CommitStatus::Committed {
        return SideRunStatus::Valid;
    }
    let prefix = side.to_uppercase();
    if let Some(diag) = manifest.diagnostics.iter().find(|d| d.side == side) {
        if diag.code.contains("TIMEOUT") || diag.code == format!("{prefix}_IMPORT_TIMEOUT") {
            return SideRunStatus::Timeout {
                reason: diag.message.clone(),
            };
        }
        if diag.code.contains("CANCELLED") || manifest.status == RunStatus::Cancelled {
            return SideRunStatus::Cancelled {
                reason: diag.message.clone(),
            };
        }
        return SideRunStatus::Failed {
            reason: diag.message.clone(),
        };
    }
    if manifest.status == RunStatus::Cancelled {
        return SideRunStatus::Cancelled {
            reason: format!("{side} 运行已取消"),
        };
    }
    SideRunStatus::Failed {
        reason: format!("{side} 提交未验收"),
    }
}
