//! 按有序逻辑行重建候选 CSV。禁止覆盖原件，货号和公式样字符串按文本写出。

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use datarepro_core::tabular::{CellRawValue, CsvReadOptions};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::csv_reader::CsvStreamReader;
use crate::hash::sha256_file_prefixed;

#[derive(Debug, Error)]
pub enum CandidateRebuildError {
    #[error("候选输出不能覆盖原件: {0}")]
    WouldOverwriteOriginal(String),
    #[error("候选输出已存在: {0}")]
    OutputExists(String),
    #[error("逻辑行号必须严格递增且存在于原表: {0}")]
    InvalidRowSet(String),
    #[error("读取原表失败: {0}")]
    Read(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

/// 候选文件中一行对应的原表坐标。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CandidateRowMap {
    pub candidate_logical_row: u64,
    pub origin_logical_row: u64,
    pub origin_physical_start_row: u64,
    pub origin_physical_end_row: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CandidateRebuildResult {
    pub output_path: PathBuf,
    pub mapping_path: PathBuf,
    pub original_digest: String,
    pub output_digest: String,
    pub row_count: u64,
    pub mapping: Vec<CandidateRowMap>,
}

/// 按给定逻辑行号重建 CSV。`logical_rows` 必须严格递增；空集合写出仅含表头的空数据表。
pub fn rebuild_csv_candidate(
    original: &Path,
    output: &Path,
    logical_rows: &[u64],
    options: &CsvReadOptions,
) -> Result<CandidateRebuildResult, CandidateRebuildError> {
    if same_path(original, output) {
        return Err(CandidateRebuildError::WouldOverwriteOriginal(
            output.display().to_string(),
        ));
    }
    if output.exists() {
        return Err(CandidateRebuildError::OutputExists(
            output.display().to_string(),
        ));
    }
    ensure_strictly_increasing(logical_rows)?;

    let original_digest = sha256_file_prefixed(original).map_err(CandidateRebuildError::Read)?;
    let wanted: BTreeSet<u64> = logical_rows.iter().copied().collect();
    let mut reader = CsvStreamReader::open_path(original, options.clone())
        .map_err(|e| CandidateRebuildError::Read(e.to_string()))?;
    let header = reader.header().columns.clone();

    if let Some(parent) = output.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut writer = csv::WriterBuilder::new()
        .delimiter(options.delimiter)
        .quote(options.quote)
        .from_path(output)
        .map_err(|e| CandidateRebuildError::Read(e.to_string()))?;
    writer
        .write_record(&header)
        .map_err(|e| CandidateRebuildError::Read(e.to_string()))?;

    let mut mapping = Vec::new();
    let mut candidate_logical_row = 0u64;
    let mut seen = BTreeSet::new();
    while let Some(row) = reader
        .next_row()
        .map_err(|e| CandidateRebuildError::Read(e.to_string()))?
    {
        if !wanted.contains(&row.logical_row) {
            continue;
        }
        seen.insert(row.logical_row);
        candidate_logical_row += 1;
        let cells: Vec<String> = if row.is_blank_row {
            vec![String::new(); header.len()]
        } else {
            row.cells.iter().map(csv_cell_text).collect()
        };
        writer
            .write_record(&cells)
            .map_err(|e| CandidateRebuildError::Read(e.to_string()))?;
        mapping.push(CandidateRowMap {
            candidate_logical_row,
            origin_logical_row: row.logical_row,
            origin_physical_start_row: row.physical_start_row,
            origin_physical_end_row: row.physical_end_row,
        });
    }
    writer
        .flush()
        .map_err(|e| CandidateRebuildError::Read(e.to_string()))?;
    drop(writer);

    if seen != wanted {
        let _ = fs::remove_file(output);
        return Err(CandidateRebuildError::InvalidRowSet(
            "请求的逻辑行超出原表范围".into(),
        ));
    }

    let mapping_path = mapping_sidecar(output);
    let mut map_file = File::create(&mapping_path)?;
    map_file.write_all(&serde_json::to_vec_pretty(&mapping)?)?;
    map_file.sync_all()?;

    let after_digest = sha256_file_prefixed(original).map_err(CandidateRebuildError::Read)?;
    if after_digest != original_digest {
        return Err(CandidateRebuildError::Read(
            "重建过程中原件摘要发生变化".into(),
        ));
    }

    Ok(CandidateRebuildResult {
        output_path: output.to_path_buf(),
        mapping_path,
        original_digest,
        output_digest: sha256_file_prefixed(output).map_err(CandidateRebuildError::Read)?,
        row_count: mapping.len() as u64,
        mapping,
    })
}

fn csv_cell_text(cell: &CellRawValue) -> String {
    cell.display_text().unwrap_or_default()
}

fn mapping_sidecar(output: &Path) -> PathBuf {
    let mut path = output.as_os_str().to_os_string();
    path.push(".origin-map.json");
    PathBuf::from(path)
}

fn ensure_strictly_increasing(rows: &[u64]) -> Result<(), CandidateRebuildError> {
    for pair in rows.windows(2) {
        if pair[0] >= pair[1] {
            return Err(CandidateRebuildError::InvalidRowSet(
                "逻辑行号必须严格递增".into(),
            ));
        }
    }
    if rows.contains(&0) {
        return Err(CandidateRebuildError::InvalidRowSet(
            "逻辑行号从 1 开始".into(),
        ));
    }
    Ok(())
}

fn same_path(left: &Path, right: &Path) -> bool {
    match (left.canonicalize(), right.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => left == right,
    }
}
