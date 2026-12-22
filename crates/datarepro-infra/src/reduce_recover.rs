//! 约简事件落盘与检查点恢复（D4-10）。
//!
//! 强制停止后可读最后已确认行集。恢复只建新子任务，不改父记录。
//! 构建变化或重验失败时拒绝沿用检查点，提示回到原件。

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use datarepro_core::candidate_verdict::CandidateVerdictKind;
use datarepro_core::contract::RunEvent;
use datarepro_core::reduce_budget::ReduceCheckpoint;
use datarepro_core::reduce_events::ReduceEventLog;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::hash::sha256_file_prefixed;

#[derive(Debug, Error)]
pub enum ReduceRecoverError {
    #[error("{0}")]
    Failed(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

/// 父运行的持久记录。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParentReduceRecord {
    pub run_id: String,
    pub left_build: String,
    pub right_build: String,
    pub confirmed: bool,
    pub checkpoint: ReduceCheckpoint,
}

/// 恢复结果。失败时只能回到原件。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveredChild {
    pub child_run_id: String,
    pub parent_run_id: String,
    pub best_rows: Vec<u64>,
    pub remaining_candidates: u64,
}

/// 把事件追加到 JSONL。
pub fn append_event(path: &Path, event: &RunEvent) -> Result<(), ReduceRecoverError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    writeln!(file, "{}", serde_json::to_string(event)?)?;
    Ok(())
}

/// 读取事件流并按序号幂等回放。
pub fn replay_events(
    path: &Path,
    run_id: &str,
    max_candidates: u64,
) -> Result<ReduceEventLog, ReduceRecoverError> {
    let mut log = ReduceEventLog::new(run_id, max_candidates);
    if !path.is_file() {
        return Ok(log);
    }
    for line in fs::read_to_string(path)?.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let event: RunEvent = serde_json::from_str(line)?;
        log.consume(&event);
    }
    Ok(log)
}

/// 保存父运行检查点。确认后才允许恢复。
pub fn save_parent_record(
    dir: &Path,
    record: &ParentReduceRecord,
) -> Result<PathBuf, ReduceRecoverError> {
    fs::create_dir_all(dir)?;
    let path = dir.join("parent.json");
    fs::write(&path, serde_json::to_vec_pretty(record)?)?;
    fs::write(
        dir.join("checkpoint.json"),
        serde_json::to_vec_pretty(&record.checkpoint)?,
    )?;
    Ok(path)
}

/// 强制停止后读取最后已确认行集。
pub fn read_last_verified_rows(dir: &Path) -> Result<Vec<u64>, ReduceRecoverError> {
    let record = load_parent(dir)?;
    if !record.confirmed {
        return Err(ReduceRecoverError::Failed(
            "没有已确认检查点，请回到原件重新约简".into(),
        ));
    }
    Ok(record.checkpoint.best_rows)
}

/// 从已确认检查点建立子任务。构建变化或重验失败则拒绝。
pub fn recover_child<F>(
    parent_dir: &Path,
    child_run_id: &str,
    left_build: &str,
    right_build: &str,
    mut reverify: F,
) -> Result<RecoveredChild, ReduceRecoverError>
where
    F: FnMut(&[u64]) -> CandidateVerdictKind,
{
    let parent_path = parent_dir.join("parent.json");
    let before = sha256_file_prefixed(&parent_path).map_err(ReduceRecoverError::Failed)?;
    let record = load_parent(parent_dir)?;
    if !record.confirmed {
        return Err(ReduceRecoverError::Failed(
            "检查点尚未确认，请回到原件重新约简".into(),
        ));
    }
    if record.left_build != left_build || record.right_build != right_build {
        return Err(ReduceRecoverError::Failed(
            "构建已变化，拒绝沿用检查点，请回到原件重新约简".into(),
        ));
    }
    if reverify(&record.checkpoint.best_rows) != CandidateVerdictKind::Hit {
        return Err(ReduceRecoverError::Failed(
            "检查点重验失败，请回到原件重新约简".into(),
        ));
    }
    let after = sha256_file_prefixed(&parent_path).map_err(ReduceRecoverError::Failed)?;
    if before != after {
        return Err(ReduceRecoverError::Failed("恢复过程改写了父记录".into()));
    }
    Ok(RecoveredChild {
        child_run_id: child_run_id.into(),
        parent_run_id: record.run_id,
        best_rows: record.checkpoint.best_rows,
        remaining_candidates: record.checkpoint.remaining_candidates,
    })
}

fn load_parent(dir: &Path) -> Result<ParentReduceRecord, ReduceRecoverError> {
    let path = dir.join("parent.json");
    if !path.is_file() {
        return Err(ReduceRecoverError::Failed("父运行记录不存在".into()));
    }
    Ok(serde_json::from_slice(&fs::read(path)?)?)
}
