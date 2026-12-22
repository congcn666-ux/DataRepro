//! 约简检查点落盘与最佳副本校验（D4-08）。
//!
//! 把最后命中的行集重建为新文件，指纹使用副本摘要。校验时重读副本并核对原件未被改写。

use std::fs;
use std::path::{Path, PathBuf};

use datarepro_core::reduce_budget::ReduceCheckpoint;
use datarepro_core::tabular::CsvReadOptions;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::candidate_rebuild::rebuild_csv_candidate;
use crate::csv_reader::CsvStreamReader;
use crate::hash::sha256_file_prefixed;

#[derive(Debug, Error)]
pub enum ReduceCheckpointError {
    #[error("{0}")]
    Failed(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

/// 已落盘的检查点与最佳副本。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedReduceCheckpoint {
    pub checkpoint_path: PathBuf,
    pub copy_path: PathBuf,
    pub mapping_path: PathBuf,
    pub original_digest: String,
    pub checkpoint: ReduceCheckpoint,
}

/// 按检查点行集重建最佳 CSV 副本，并把文件摘要写入检查点指纹。
pub fn save_best_checkpoint(
    original: &Path,
    work_dir: &Path,
    checkpoint: &ReduceCheckpoint,
    options: &CsvReadOptions,
) -> Result<SavedReduceCheckpoint, ReduceCheckpointError> {
    if checkpoint.success || checkpoint.row_minimal || checkpoint.independently_rechecked {
        return Err(ReduceCheckpointError::Failed(
            "未独立复验前不能写入成功或逐行最小标记".into(),
        ));
    }
    fs::create_dir_all(work_dir)?;
    let original_digest = sha256_file_prefixed(original).map_err(ReduceCheckpointError::Failed)?;
    let copy_path = work_dir.join("best.csv");
    let rebuilt = rebuild_csv_candidate(original, &copy_path, &checkpoint.best_rows, options)
        .map_err(|err| ReduceCheckpointError::Failed(err.to_string()))?;
    let mut stored = checkpoint.clone();
    stored.fingerprint = rebuilt.output_digest.clone();
    let checkpoint_path = work_dir.join("checkpoint.json");
    fs::write(
        &checkpoint_path,
        serde_json::to_vec_pretty(&stored).map_err(ReduceCheckpointError::Json)?,
    )?;
    if sha256_file_prefixed(original).map_err(ReduceCheckpointError::Failed)? != original_digest {
        return Err(ReduceCheckpointError::Failed(
            "保存检查点时原件摘要发生变化".into(),
        ));
    }
    Ok(SavedReduceCheckpoint {
        checkpoint_path,
        copy_path,
        mapping_path: rebuilt.mapping_path,
        original_digest,
        checkpoint: stored,
    })
}

/// 重读检查点、副本摘要和原行映射，确认最佳副本可校验。
pub fn verify_best_checkpoint(
    saved: &SavedReduceCheckpoint,
    original: &Path,
    options: &CsvReadOptions,
) -> Result<(), ReduceCheckpointError> {
    let loaded: ReduceCheckpoint = serde_json::from_slice(&fs::read(&saved.checkpoint_path)?)?;
    if loaded != saved.checkpoint {
        return Err(ReduceCheckpointError::Failed(
            "磁盘检查点与保存结果不一致".into(),
        ));
    }
    if loaded.success || loaded.row_minimal || loaded.independently_rechecked {
        return Err(ReduceCheckpointError::Failed(
            "未独立复验的检查点带有成功或逐行最小标记".into(),
        ));
    }
    let digest = sha256_file_prefixed(&saved.copy_path).map_err(ReduceCheckpointError::Failed)?;
    if digest != loaded.fingerprint {
        return Err(ReduceCheckpointError::Failed(
            "最佳副本摘要与检查点指纹不一致".into(),
        ));
    }
    let mapping: Vec<crate::candidate_rebuild::CandidateRowMap> =
        serde_json::from_slice(&fs::read(&saved.mapping_path)?)?;
    let origin_rows: Vec<u64> = mapping.iter().map(|row| row.origin_logical_row).collect();
    if origin_rows != loaded.best_rows {
        return Err(ReduceCheckpointError::Failed(
            "最佳副本行映射与检查点行集不一致".into(),
        ));
    }
    let mut reader = CsvStreamReader::open_path(&saved.copy_path, options.clone())
        .map_err(|err| ReduceCheckpointError::Failed(err.to_string()))?;
    let mut count = 0_u64;
    while reader
        .next_row()
        .map_err(|err| ReduceCheckpointError::Failed(err.to_string()))?
        .is_some()
    {
        count += 1;
    }
    if count != loaded.best_rows.len() as u64 {
        return Err(ReduceCheckpointError::Failed(
            "最佳副本重读行数与检查点不一致".into(),
        ));
    }
    let original_digest = sha256_file_prefixed(original).map_err(ReduceCheckpointError::Failed)?;
    if original_digest != saved.original_digest {
        return Err(ReduceCheckpointError::Failed(
            "校验时原件摘要发生变化".into(),
        ));
    }
    Ok(())
}
