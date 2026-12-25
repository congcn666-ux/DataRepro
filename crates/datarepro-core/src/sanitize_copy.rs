//! D7-02：样本专用一致替换与纯数据逐字段校验（F12，覆盖 F12-T01）。
//!
//! 映射表仅保存在本次处理的内存中，故意不实现 `Serialize`，防止意外写入副本或报告。

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::contract::FieldType;
use crate::tabular::{CellRawValue, TabularRow};

/// 单列替换统计（仅含计数，绝不包含任何原值或映射明细）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SanitizeColumnStats {
    pub input_column: String,
    pub total_rows: u64,
    pub replaced_cells: u64,
    pub preserved_null_cells: u64,
    pub distinct_values_mapped: u64,
}

/// 逐字段校验或防泄漏审计发现的问题（仅含坐标与类别，不回显原始敏感值）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SanitizeAuditFinding {
    pub kind: String,
    pub location: String,
    pub message: String,
}

/// 本次样本专用一致替换会话。
///
/// 刻意不派生 `Serialize` / `Deserialize`，避免映射表随副本、日志或报告意外输出。
#[derive(Debug, Default)]
pub struct SampleReplacementSession {
    /// `col_idx -> (original_text -> replacement_text)`
    per_column: BTreeMap<usize, BTreeMap<String, String>>,
    /// `col_idx -> used_replacements`（防止与同列原值或其它替换值碰撞）
    used_tokens: BTreeMap<usize, BTreeSet<String>>,
    /// `col_idx -> next_seq`
    next_seq: BTreeMap<usize, u64>,
    /// 本次已替换的非空原文集合（仅在内存中供重读防泄漏校验使用，不对外序列化）
    replaced_originals: BTreeSet<String>,
}

impl SampleReplacementSession {
    pub fn new() -> Self {
        Self::default()
    }

    /// 获取本次已替换的非空原文列表（仅用于内存中即时防泄漏扫描）。
    pub fn replaced_originals(&self) -> Vec<String> {
        self.replaced_originals.iter().cloned().collect()
    }

    /// 对一列中已存在的原值做预登记，确保新生成的合成占位符不与任何原值碰撞。
    pub fn reserve_existing_values(&mut self, col_idx: usize, values: &[String]) {
        let used = self.used_tokens.entry(col_idx).or_default();
        for val in values {
            if !val.is_empty() {
                used.insert(val.clone());
            }
        }
    }

    /// 对指定单元格执行一致替换；空值或空串或声明的空值标记原样保留。
    pub fn replace_cell(
        &mut self,
        col_idx: usize,
        cell: &CellRawValue,
        field_type: Option<FieldType>,
        null_markers: &[String],
    ) -> (CellRawValue, bool) {
        match cell {
            CellRawValue::Null => (CellRawValue::Null, false),
            CellRawValue::Text { value } => {
                if value.is_empty() || null_markers.iter().any(|m| m == value) {
                    return (cell.clone(), false);
                }
                let replacement = self.map_value(col_idx, value, field_type);
                (CellRawValue::Text { value: replacement }, true)
            }
            CellRawValue::Integer {
                value,
                number_format,
                leading_zero_format_risk,
            } => {
                let raw = value.to_string();
                let replacement = self.map_integer(col_idx, &raw);
                let parsed = replacement.parse::<i64>().unwrap_or(900_001);
                (
                    CellRawValue::Integer {
                        value: parsed,
                        number_format: number_format.clone(),
                        leading_zero_format_risk: *leading_zero_format_risk,
                    },
                    true,
                )
            }
            CellRawValue::Number {
                value_text,
                number_format,
                leading_zero_format_risk,
            } => {
                let replacement = self.map_decimal(col_idx, value_text);
                (
                    CellRawValue::Number {
                        value_text: replacement,
                        number_format: number_format.clone(),
                        leading_zero_format_risk: *leading_zero_format_risk,
                    },
                    true,
                )
            }
            CellRawValue::Boolean { value } => {
                let raw = value.to_string();
                let mapped = !*value;
                self.replaced_originals.insert(raw);
                (CellRawValue::Boolean { value: mapped }, true)
            }
            CellRawValue::DateTimeSerial {
                serial,
                number_format,
            } => {
                let raw = format!("{serial:.6}");
                let mapped_str = self.map_serial(col_idx, &raw);
                let mapped_serial = mapped_str.parse::<f64>().unwrap_or(36_526.0);
                (
                    CellRawValue::DateTimeSerial {
                        serial: mapped_serial,
                        number_format: number_format.clone(),
                    },
                    true,
                )
            }
        }
    }

    fn map_value(
        &mut self,
        col_idx: usize,
        original: &str,
        field_type: Option<FieldType>,
    ) -> String {
        if let Some(existing) = self.per_column.get(&col_idx).and_then(|m| m.get(original)) {
            return existing.clone();
        }
        self.replaced_originals.insert(original.to_string());
        let seq_entry = self.next_seq.entry(col_idx).or_insert(0);
        let used = self.used_tokens.entry(col_idx).or_default();

        let candidate = loop {
            *seq_entry += 1;
            let seq = *seq_entry;
            let cand = format_replacement_text(col_idx, seq, original, field_type);
            if cand != original && !used.contains(&cand) {
                used.insert(cand.clone());
                break cand;
            }
        };
        self.per_column
            .entry(col_idx)
            .or_default()
            .insert(original.to_string(), candidate.clone());
        candidate
    }

    fn map_integer(&mut self, col_idx: usize, original: &str) -> String {
        if let Some(existing) = self.per_column.get(&col_idx).and_then(|m| m.get(original)) {
            return existing.clone();
        }
        self.replaced_originals.insert(original.to_string());
        let seq_entry = self.next_seq.entry(col_idx).or_insert(0);
        let used = self.used_tokens.entry(col_idx).or_default();
        let candidate = loop {
            *seq_entry += 1;
            let cand = (900_000_u64 + *seq_entry).to_string();
            if cand != original && !used.contains(&cand) {
                used.insert(cand.clone());
                break cand;
            }
        };
        self.per_column
            .entry(col_idx)
            .or_default()
            .insert(original.to_string(), candidate.clone());
        candidate
    }

    fn map_decimal(&mut self, col_idx: usize, original: &str) -> String {
        if let Some(existing) = self.per_column.get(&col_idx).and_then(|m| m.get(original)) {
            return existing.clone();
        }
        self.replaced_originals.insert(original.to_string());
        let decimals = original
            .split_once('.')
            .map(|(_, frac)| frac.len().min(6))
            .unwrap_or(2);
        let seq_entry = self.next_seq.entry(col_idx).or_insert(0);
        let used = self.used_tokens.entry(col_idx).or_default();
        let candidate = loop {
            *seq_entry += 1;
            let whole = 900_000_u64 + *seq_entry;
            let cand = if decimals == 0 {
                whole.to_string()
            } else {
                format!("{whole}.{:0width$}", *seq_entry % 100, width = decimals)
            };
            if cand != original && !used.contains(&cand) {
                used.insert(cand.clone());
                break cand;
            }
        };
        self.per_column
            .entry(col_idx)
            .or_default()
            .insert(original.to_string(), candidate.clone());
        candidate
    }

    fn map_serial(&mut self, col_idx: usize, original: &str) -> String {
        if let Some(existing) = self.per_column.get(&col_idx).and_then(|m| m.get(original)) {
            return existing.clone();
        }
        self.replaced_originals.insert(original.to_string());
        let seq_entry = self.next_seq.entry(col_idx).or_insert(0);
        let used = self.used_tokens.entry(col_idx).or_default();
        let candidate = loop {
            *seq_entry += 1;
            // 36526 对应 2000-01-01（Excel 序列）
            let cand = format!("{}.0", 36_525_u64 + *seq_entry);
            if cand != original && !used.contains(&cand) {
                used.insert(cand.clone());
                break cand;
            }
        };
        self.per_column
            .entry(col_idx)
            .or_default()
            .insert(original.to_string(), candidate.clone());
        candidate
    }

    pub fn distinct_mapped_count(&self, col_idx: usize) -> u64 {
        self.per_column
            .get(&col_idx)
            .map(|m| m.len() as u64)
            .unwrap_or(0)
    }
}

/// 根据字段类型与原值格式保留必要格式（如 ISO 时间戳 / 日期），防止替换后破坏解析。
fn format_replacement_text(
    col_idx: usize,
    seq: u64,
    original: &str,
    field_type: Option<FieldType>,
) -> String {
    if matches!(field_type, Some(FieldType::Date)) || looks_like_iso_date(original) {
        let day = ((seq - 1) % 28) + 1;
        let month = (((seq - 1) / 28) % 12) + 1;
        let year = 2000 + ((seq - 1) / (28 * 12));
        return format!("{year:04}-{month:02}-{day:02}");
    }
    if matches!(field_type, Some(FieldType::DateTime)) || looks_like_iso_datetime(original) {
        let day = ((seq - 1) % 28) + 1;
        let month = (((seq - 1) / 28) % 12) + 1;
        let year = 2000 + ((seq - 1) / (28 * 12));
        let suffix = if original.ends_with('Z') { "Z" } else { "" };
        return format!("{year:04}-{month:02}-{day:02}T00:00:00{suffix}");
    }
    if matches!(field_type, Some(FieldType::Integer)) {
        return (900_000_u64 + seq).to_string();
    }
    if matches!(field_type, Some(FieldType::Decimal)) {
        return format!("{}.00", 900_000_u64 + seq);
    }
    format!("REPL_C{}_{seq:04}", col_idx + 1)
}

fn looks_like_iso_date(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b[0..4].iter().all(u8::is_ascii_digit)
        && b[5..7].iter().all(u8::is_ascii_digit)
        && b[8..10].iter().all(u8::is_ascii_digit)
}

fn looks_like_iso_datetime(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 19
        && looks_like_iso_date(&s[0..10])
        && (b[10] == b'T' || b[10] == b' ')
        && b[13] == b':'
        && b[16] == b':'
}

/// 在内存中执行一致替换，返回新行集与按列统计（不返回映射表）。
pub fn apply_consistent_replacements(
    headers: &[String],
    rows: &[TabularRow],
    selected_indices: &BTreeSet<usize>,
    col_types: &BTreeMap<usize, FieldType>,
    col_null_markers: &BTreeMap<usize, Vec<String>>,
    session: &mut SampleReplacementSession,
) -> (Vec<TabularRow>, Vec<SanitizeColumnStats>) {
    for &col_idx in selected_indices {
        let existing: Vec<String> = rows
            .iter()
            .filter_map(|r| r.cells.get(col_idx).and_then(CellRawValue::display_text))
            .collect();
        session.reserve_existing_values(col_idx, &existing);
    }

    let mut replaced_counts: BTreeMap<usize, u64> = BTreeMap::new();
    let mut null_counts: BTreeMap<usize, u64> = BTreeMap::new();
    let mut out_rows = Vec::with_capacity(rows.len());

    for row in rows {
        if row.is_blank_row {
            out_rows.push(row.clone());
            for &col_idx in selected_indices {
                *null_counts.entry(col_idx).or_insert(0) += 1;
            }
            continue;
        }
        let mut new_cells = Vec::with_capacity(row.cells.len());
        for (col_idx, cell) in row.cells.iter().enumerate() {
            if selected_indices.contains(&col_idx) {
                let markers = col_null_markers
                    .get(&col_idx)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                let (replaced, changed) =
                    session.replace_cell(col_idx, cell, col_types.get(&col_idx).copied(), markers);
                if changed {
                    *replaced_counts.entry(col_idx).or_insert(0) += 1;
                } else {
                    *null_counts.entry(col_idx).or_insert(0) += 1;
                }
                new_cells.push(replaced);
            } else {
                new_cells.push(cell.clone());
            }
        }
        out_rows.push(TabularRow {
            logical_row: row.logical_row,
            physical_start_row: row.physical_start_row,
            physical_end_row: row.physical_end_row,
            cells: new_cells,
            is_blank_row: row.is_blank_row,
        });
    }

    let stats = selected_indices
        .iter()
        .map(|&col_idx| SanitizeColumnStats {
            input_column: headers
                .get(col_idx)
                .cloned()
                .unwrap_or_else(|| format!("col_{}", col_idx + 1)),
            total_rows: rows.len() as u64,
            replaced_cells: *replaced_counts.get(&col_idx).unwrap_or(&0),
            preserved_null_cells: *null_counts.get(&col_idx).unwrap_or(&0),
            distinct_values_mapped: session.distinct_mapped_count(col_idx),
        })
        .collect();

    (out_rows, stats)
}

/// 逐行逐字段校验重读后的表格：
/// 1. 行数与列数一致；
/// 2. 未选中列值保持一致；
/// 3. 选中列值与预期替换值一致，且无已替换非空原值残留（防止直接复制原值伪造成功）。
pub fn verify_reread_sanitized_rows(
    headers: &[String],
    original_rows: &[TabularRow],
    expected_rows: &[TabularRow],
    reread_rows: &[TabularRow],
    selected_indices: &BTreeSet<usize>,
    col_null_markers: &BTreeMap<usize, Vec<String>>,
    forbidden_originals: &[String],
) -> Vec<SanitizeAuditFinding> {
    let mut findings = Vec::new();
    if reread_rows.len() != expected_rows.len() || reread_rows.len() != original_rows.len() {
        findings.push(SanitizeAuditFinding {
            kind: "row_count_mismatch".into(),
            location: "table".into(),
            message: format!(
                "重读行数 {} 与预期 {} 不一致",
                reread_rows.len(),
                expected_rows.len()
            ),
        });
        return findings;
    }

    let forbidden: BTreeSet<&str> = forbidden_originals
        .iter()
        .map(String::as_str)
        .filter(|s| !s.is_empty())
        .collect();

    for (idx, ((orig, exp), actual)) in original_rows
        .iter()
        .zip(expected_rows.iter())
        .zip(reread_rows.iter())
        .enumerate()
    {
        let row_num = idx + 1;
        if actual.is_blank_row != exp.is_blank_row {
            findings.push(SanitizeAuditFinding {
                kind: "blank_row_mismatch".into(),
                location: format!("row:{row_num}"),
                message: "重读空行状态与预期不一致".into(),
            });
            continue;
        }
        if actual.cells.len() != exp.cells.len() {
            findings.push(SanitizeAuditFinding {
                kind: "column_count_mismatch".into(),
                location: format!("row:{row_num}"),
                message: "重读列数与预期不一致".into(),
            });
            continue;
        }
        for (col_idx, ((orig_cell, exp_cell), actual_cell)) in orig
            .cells
            .iter()
            .zip(exp.cells.iter())
            .zip(actual.cells.iter())
            .enumerate()
        {
            let col_name = headers
                .get(col_idx)
                .map(String::as_str)
                .unwrap_or("unknown");
            if !cells_equivalent(actual_cell, exp_cell) {
                findings.push(SanitizeAuditFinding {
                    kind: "field_roundtrip_mismatch".into(),
                    location: format!("row:{row_num},col:{col_name}"),
                    message: format!("第 {row_num} 行列 `{col_name}` 重读结果与预期不一致"),
                });
            }
            if selected_indices.contains(&col_idx) {
                let markers = col_null_markers
                    .get(&col_idx)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                if let Some(actual_text) = actual_cell.display_text() {
                    if !actual_text.is_empty() && !markers.iter().any(|m| m == &actual_text) {
                        if let Some(orig_text) = orig_cell.display_text() {
                            if !orig_text.is_empty() && actual_text == orig_text {
                                findings.push(SanitizeAuditFinding {
                                    kind: "original_value_not_replaced".into(),
                                    location: format!("row:{row_num},col:{col_name}"),
                                    message: format!(
                                        "选中列 `{col_name}` 第 {row_num} 行仍保留原值，阻止发布"
                                    ),
                                });
                            }
                        }
                        if forbidden.contains(actual_text.as_str()) {
                            findings.push(SanitizeAuditFinding {
                                kind: "original_value_leaked".into(),
                                location: format!("row:{row_num},col:{col_name}"),
                                message: format!(
                                    "选中列 `{col_name}` 第 {row_num} 行检测到已替换原值残留，阻止发布"
                                ),
                            });
                        }
                    }
                }
            }
        }
    }
    findings
}

fn cells_equivalent(left: &CellRawValue, right: &CellRawValue) -> bool {
    match (left, right) {
        (CellRawValue::Null, CellRawValue::Null) => true,
        (CellRawValue::Null, CellRawValue::Text { value })
        | (CellRawValue::Text { value }, CellRawValue::Null) => value.is_empty(),
        (CellRawValue::Text { value: a }, CellRawValue::Text { value: b }) => a == b,
        (CellRawValue::Integer { value: a, .. }, CellRawValue::Integer { value: b, .. }) => a == b,
        (
            CellRawValue::Number { value_text: a, .. },
            CellRawValue::Number { value_text: b, .. },
        ) => a == b,
        (CellRawValue::Boolean { value: a }, CellRawValue::Boolean { value: b }) => a == b,
        (
            CellRawValue::DateTimeSerial { serial: a, .. },
            CellRawValue::DateTimeSerial { serial: b, .. },
        ) => (a - b).abs() < 1e-9,
        _ => left.display_text() == right.display_text(),
    }
}
