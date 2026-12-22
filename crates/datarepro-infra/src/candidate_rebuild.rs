//! 按有序逻辑行重建候选 CSV / 纯值 XLSX。禁止覆盖原件，货号和公式样字符串按文本写出。

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use datarepro_core::tabular::{CellRawValue, CsvReadOptions, TabularRow};
use rust_xlsxwriter::{Format, Workbook};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::csv_reader::CsvStreamReader;
use crate::hash::sha256_file_prefixed;
use crate::xlsx_reader::read_xlsx_rows;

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
    #[error("候选重读后类型或值发生不可解释变化: {0}")]
    RoundtripMismatch(String),
    #[error("单元格无法按原类型重建: {0}")]
    UnrebuildableCell(String),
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

/// 按给定逻辑行号重建纯值 XLSX。保留工作表名、空行和原始类型，写完后用读取器重读核对。
pub fn rebuild_xlsx_candidate(
    original: &Path,
    output: &Path,
    logical_rows: &[u64],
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
    let source =
        read_xlsx_rows(original, None).map_err(|e| CandidateRebuildError::Read(e.to_string()))?;
    let wanted: BTreeSet<u64> = logical_rows.iter().copied().collect();
    let selected: Vec<&TabularRow> = source
        .rows
        .iter()
        .filter(|row| wanted.contains(&row.logical_row))
        .collect();
    if selected.len() != wanted.len() {
        return Err(CandidateRebuildError::InvalidRowSet(
            "请求的逻辑行超出原表范围".into(),
        ));
    }

    if let Some(parent) = output.parent() {
        fs::create_dir_all(parent)?;
    }

    let mut workbook = Workbook::new();
    let sheet = workbook.add_worksheet();
    if let Some(name) = source.header.sheet_name.as_deref() {
        sheet
            .set_name(name)
            .map_err(|e| CandidateRebuildError::Read(e.to_string()))?;
    }
    for (col, name) in source.header.columns.iter().enumerate() {
        sheet
            .write_string(0, col as u16, name)
            .map_err(|e| CandidateRebuildError::Read(e.to_string()))?;
    }

    let mut mapping = Vec::new();
    for (idx, row) in selected.iter().enumerate() {
        let candidate_logical_row = (idx as u64) + 1;
        let excel_row = candidate_logical_row as u32;
        if !row.is_blank_row {
            for (col, cell) in row.cells.iter().enumerate() {
                write_xlsx_cell(sheet, excel_row, col as u16, cell)?;
            }
        }
        mapping.push(CandidateRowMap {
            candidate_logical_row,
            origin_logical_row: row.logical_row,
            origin_physical_start_row: row.physical_start_row,
            origin_physical_end_row: row.physical_end_row,
        });
    }
    workbook
        .save(output)
        .map_err(|e| CandidateRebuildError::Read(e.to_string()))?;

    if let Err(err) = verify_xlsx_roundtrip(
        output,
        &source.header.columns,
        source.header.sheet_name.as_deref(),
        &selected,
    ) {
        let _ = fs::remove_file(output);
        return Err(err);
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

fn write_xlsx_cell(
    sheet: &mut rust_xlsxwriter::Worksheet,
    row: u32,
    col: u16,
    cell: &CellRawValue,
) -> Result<(), CandidateRebuildError> {
    match cell {
        CellRawValue::Null => Ok(()),
        CellRawValue::Text { value } => {
            if value.is_empty() {
                Ok(())
            } else {
                sheet
                    .write_string(row, col, value)
                    .map(|_| ())
                    .map_err(|e| CandidateRebuildError::Read(e.to_string()))
            }
        }
        CellRawValue::Boolean { value } => sheet
            .write_boolean(row, col, *value)
            .map(|_| ())
            .map_err(|e| CandidateRebuildError::Read(e.to_string())),
        CellRawValue::Integer {
            value,
            number_format,
            ..
        } => write_xlsx_number(
            sheet,
            row,
            col,
            *value as f64,
            Some(*value),
            number_format.as_deref(),
        ),
        CellRawValue::Number {
            value_text,
            number_format,
            ..
        } => {
            let parsed = value_text.parse::<f64>().map_err(|_| {
                CandidateRebuildError::UnrebuildableCell(format!("无法解析数值 {value_text}"))
            })?;
            write_xlsx_number(sheet, row, col, parsed, None, number_format.as_deref())
        }
        CellRawValue::DateTimeSerial {
            serial,
            number_format,
        } => write_xlsx_number(sheet, row, col, *serial, None, number_format.as_deref()),
    }
}

fn write_xlsx_number(
    sheet: &mut rust_xlsxwriter::Worksheet,
    row: u32,
    col: u16,
    number: f64,
    exact_int: Option<i64>,
    number_format: Option<&str>,
) -> Result<(), CandidateRebuildError> {
    if !number.is_finite() {
        return Err(CandidateRebuildError::UnrebuildableCell(
            "数值不是有限值".into(),
        ));
    }
    if let Some(exact_int) = exact_int {
        if exact_int.unsigned_abs() > (1u64 << 53) && (exact_int as f64) as i64 != exact_int {
            return Err(CandidateRebuildError::UnrebuildableCell(format!(
                "整数 {exact_int} 超出可精确重建范围"
            )));
        }
    }
    let result = if let Some(fmt) = number_format {
        let format = Format::new().set_num_format(fmt);
        sheet.write_number_with_format(row, col, number, &format)
    } else {
        sheet.write_number(row, col, number)
    };
    result
        .map(|_| ())
        .map_err(|e| CandidateRebuildError::Read(e.to_string()))
}

fn verify_xlsx_roundtrip(
    output: &Path,
    columns: &[String],
    sheet_name: Option<&str>,
    selected: &[&TabularRow],
) -> Result<(), CandidateRebuildError> {
    let reread =
        read_xlsx_rows(output, None).map_err(|e| CandidateRebuildError::Read(e.to_string()))?;
    if reread.header.columns != columns {
        return Err(CandidateRebuildError::RoundtripMismatch(
            "表头列与原表不一致".into(),
        ));
    }
    if reread.header.sheet_name.as_deref() != sheet_name {
        return Err(CandidateRebuildError::RoundtripMismatch(
            "工作表名与原表不一致".into(),
        ));
    }
    if reread.rows.len() != selected.len() {
        return Err(CandidateRebuildError::RoundtripMismatch(format!(
            "重读行数 {} 与候选 {} 不一致",
            reread.rows.len(),
            selected.len()
        )));
    }
    for (actual, expected) in reread.rows.iter().zip(selected.iter()) {
        if actual.is_blank_row != expected.is_blank_row {
            return Err(CandidateRebuildError::RoundtripMismatch(format!(
                "候选第 {} 行空行标记变化",
                actual.logical_row
            )));
        }
        if actual.cells.len() != expected.cells.len() {
            return Err(CandidateRebuildError::RoundtripMismatch(
                "重读列数变化".into(),
            ));
        }
        for (col, (left, right)) in actual.cells.iter().zip(expected.cells.iter()).enumerate() {
            if !cells_roundtrip_eq(left, right) {
                return Err(CandidateRebuildError::RoundtripMismatch(format!(
                    "候选第 {} 行第 {} 列类型或值变化",
                    actual.logical_row,
                    col + 1
                )));
            }
        }
    }
    Ok(())
}

fn cells_roundtrip_eq(actual: &CellRawValue, expected: &CellRawValue) -> bool {
    match (actual, expected) {
        (CellRawValue::Text { value: a }, CellRawValue::Text { value: b }) => a == b,
        (CellRawValue::Integer { value: a, .. }, CellRawValue::Integer { value: b, .. }) => a == b,
        (
            CellRawValue::Number { value_text: a, .. },
            CellRawValue::Number { value_text: b, .. },
        ) => a == b || numbers_close(a, b),
        (CellRawValue::Boolean { value: a }, CellRawValue::Boolean { value: b }) => a == b,
        (
            CellRawValue::DateTimeSerial { serial: a, .. },
            CellRawValue::DateTimeSerial { serial: b, .. },
        ) => (a - b).abs() < 1e-9,
        (CellRawValue::Null, CellRawValue::Null) => true,
        (CellRawValue::Null, CellRawValue::Text { value })
        | (CellRawValue::Text { value }, CellRawValue::Null) => value.is_empty(),
        _ => false,
    }
}

fn numbers_close(left: &str, right: &str) -> bool {
    match (left.parse::<f64>(), right.parse::<f64>()) {
        (Ok(a), Ok(b)) => (a - b).abs() <= f64::EPSILON * a.abs().max(b.abs()).max(1.0),
        _ => false,
    }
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
