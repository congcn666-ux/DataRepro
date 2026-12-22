//! 从已存快照记录生成来源追踪。分类规则在 core，这里读取快照来源并索引输入键。

use std::collections::BTreeMap;
use std::path::Path;

use datarepro_core::canonical::{canonicalize_raw_cell, CanonicalValue, CompositeKey};
use datarepro_core::rules::CompiledContract;
use datarepro_core::source_trace::{trace_output_record, InputKeyRow, SourceTrace};
use datarepro_core::tabular::CsvReadOptions;

use crate::csv_reader::CsvStreamReader;
use crate::snapshot_store::{SnapshotIngestError, StoredSnapshotRecord};

/// 使用快照中保存的 `source_refs` 追踪，不把兼容字段里的序号回退当成直接证据。
pub fn trace_stored_record(
    record: &StoredSnapshotRecord,
    input_rows: &[InputKeyRow],
) -> SourceTrace {
    trace_output_record(
        record.snapshot_id.clone(),
        record.ordinal,
        record.key_token.clone(),
        &record.source_refs,
        input_rows,
    )
}

/// 删除来源信息后的追踪：忽略已存映射，只保留精确键推断或未知。
pub fn trace_stored_record_without_sources(
    record: &StoredSnapshotRecord,
    input_rows: &[InputKeyRow],
) -> SourceTrace {
    trace_output_record(
        record.snapshot_id.clone(),
        record.ordinal,
        record.key_token.clone(),
        &[],
        input_rows,
    )
}

/// 读取原始 CSV，按输入映射和业务键建立精确键索引。物理行范围来自解析器，不按记录号推算。
pub fn index_csv_input_keys(
    path: &Path,
    compiled: &CompiledContract,
    csv_options: &CsvReadOptions,
) -> Result<Vec<InputKeyRow>, SnapshotIngestError> {
    let mut reader = CsvStreamReader::open_path(path, csv_options.clone())
        .map_err(|e| SnapshotIngestError::InvalidInput(e.to_string()))?;
    let header = reader.header().columns.clone();
    let header_pos: BTreeMap<&str, usize> = header
        .iter()
        .enumerate()
        .map(|(i, name)| (name.as_str(), i))
        .collect();

    let mut mapped = Vec::new();
    for (src, canon) in &compiled.contract.input_mapping {
        if let Some(&idx) = header_pos.get(src.as_str()) {
            mapped.push((idx, canon.clone()));
        } else if compiled.key_set.contains(canon) {
            return Err(SnapshotIngestError::MissingRequiredColumn {
                column: src.clone(),
                canonical: canon.clone(),
            });
        }
    }

    let mut out = Vec::new();
    while let Some(row) = reader
        .next_row()
        .map_err(|e| SnapshotIngestError::InvalidInput(e.to_string()))?
    {
        let mut canonical_fields = BTreeMap::new();
        for (col_idx, canon_name) in &mapped {
            if let Some(spec) = compiled.field_index.get(canon_name) {
                if let Ok(cv) = canonicalize_raw_cell(row.cells.get(*col_idx), spec) {
                    canonical_fields.insert(canon_name.clone(), cv);
                }
            }
        }
        for field in &compiled.contract.fields {
            canonical_fields
                .entry(field.canonical_name.clone())
                .or_insert(CanonicalValue::Missing);
        }
        let key_token = CompositeKey::build(&compiled.contract.business_keys, &canonical_fields)
            .ok()
            .map(|key| key.token);
        out.push(InputKeyRow {
            logical_row: row.logical_row,
            physical_start_row: row.physical_start_row,
            physical_end_row: row.physical_end_row,
            origin_row: Some(row.logical_row),
            key_token,
        });
    }
    Ok(out)
}
