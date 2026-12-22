//! 跨进程查询与取消。取消只写单次标记，由持锁运行消费。
use crate::compare_service::CompareManifest;
use crate::project_store::{ProjectStore, ProjectStoreError};
use datarepro_core::lifecycle::RunStatus;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum RunControlError {
    #[error("{0}")]
    Invalid(String),
    #[error(transparent)]
    Store(#[from] ProjectStoreError),
    #[error("I/O 错误：{0}")]
    Io(#[from] std::io::Error),
    #[error("清单损坏：{0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RunStatusReport {
    pub project_id: String,
    pub run_id: String,
    pub status: String,
    pub outcome: String,
    pub terminal: bool,
    pub left_accepted: bool,
    pub right_accepted: bool,
    pub failed_sides: Vec<String>,
    pub unexecuted_steps: Vec<String>,
    pub left_invocation_id: Option<String>,
    pub right_invocation_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CancelReport {
    pub project_id: String,
    pub run_id: String,
    pub status: String,
    pub outcome: String,
    pub accepted: bool,
    pub unchanged: bool,
}

pub fn query_run_status(
    project_dir: &Path,
    run_id: &str,
) -> Result<RunStatusReport, RunControlError> {
    let project = open_project(project_dir)?;
    let run = project
        .get_frozen_run(run_id)
        .map_err(|_| RunControlError::Invalid("本项目没有该任务".into()))?;
    if run.project_id != project.meta()?.project_id {
        return Err(RunControlError::Invalid("任务不属于该项目".into()));
    }
    let manifest = read_manifest(project.root(), run_id)?;
    let status = RunStatus::parse(&run.status).unwrap_or(RunStatus::Interrupted);
    let mut failed_sides = Vec::new();
    let mut left_accepted = false;
    let mut right_accepted = false;
    let mut unexecuted = Vec::new();
    let mut left_invocation_id = None;
    let mut right_invocation_id = None;
    if let Some(manifest) = manifest {
        left_accepted = manifest.left_snapshot.is_some();
        right_accepted = manifest.right_snapshot.is_some();
        unexecuted = manifest.unexecuted_steps;
        left_invocation_id = manifest.left_invocation_id;
        right_invocation_id = manifest.right_invocation_id;
        for diag in manifest.diagnostics {
            if !failed_sides.contains(&diag.side) {
                failed_sides.push(diag.side);
            }
        }
    }
    Ok(RunStatusReport {
        project_id: run.project_id,
        run_id: run.run_id,
        status: run.status,
        outcome: run.outcome,
        terminal: status.is_terminal(),
        left_accepted,
        right_accepted,
        failed_sides,
        unexecuted_steps: unexecuted,
        left_invocation_id,
        right_invocation_id,
    })
}

pub fn request_run_cancel(
    project_dir: &Path,
    run_id: &str,
) -> Result<CancelReport, RunControlError> {
    let project = open_project(project_dir)?;
    let run = project
        .get_frozen_run(run_id)
        .map_err(|_| RunControlError::Invalid("本项目没有该任务".into()))?;
    let status = RunStatus::parse(&run.status)
        .map_err(|e| RunControlError::Invalid(format!("运行状态无效: {e}")))?;
    if status.is_terminal() {
        return Ok(CancelReport {
            project_id: run.project_id,
            run_id: run.run_id,
            status: run.status,
            outcome: run.outcome,
            accepted: false,
            unchanged: true,
        });
    }
    let marker = cancel_marker(project.root(), run_id);
    if let Some(parent) = marker.parent() {
        fs::create_dir_all(parent)?;
    }
    let accepted = match File::create_new(&marker) {
        Ok(_) => true,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => false,
        Err(e) => return Err(e.into()),
    };
    Ok(CancelReport {
        project_id: run.project_id,
        run_id: run.run_id,
        status: run.status,
        outcome: run.outcome,
        accepted,
        unchanged: false,
    })
}

pub fn cancel_marker(project_root: &Path, run_id: &str) -> PathBuf {
    project_root
        .join("runs")
        .join(run_id)
        .join("cancel.request")
}

pub fn cancel_requested(project_root: &Path, run_id: &str) -> bool {
    cancel_marker(project_root, run_id).is_file()
}

pub fn consume_cancel_marker(project_root: &Path, run_id: &str) -> std::io::Result<bool> {
    let marker = cancel_marker(project_root, run_id);
    if marker.is_file() {
        fs::remove_file(marker)?;
        Ok(true)
    } else {
        Ok(false)
    }
}

fn open_project(project_dir: &Path) -> Result<ProjectStore, RunControlError> {
    ProjectStore::open(project_dir)
        .map(|(store, _)| store)
        .map_err(|e| match e {
            ProjectStoreError::NotAProject(_)
            | ProjectStoreError::UnsupportedSchemaVersion { .. }
            | ProjectStoreError::NotFound(_) => {
                RunControlError::Invalid(format!("打开项目失败: {e}"))
            }
            other => other.into(),
        })
}

fn read_manifest(
    project_root: &Path,
    run_id: &str,
) -> Result<Option<CompareManifest>, RunControlError> {
    let path = project_root
        .join("runs")
        .join(run_id)
        .join("compare_manifest.json");
    if !path.is_file() {
        return Ok(None);
    }
    Ok(Some(serde_json::from_str(&fs::read_to_string(path)?)?))
}
