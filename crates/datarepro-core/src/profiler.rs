//! 流式预览与全量字段风险剖析（D1-09，覆盖 F03-T01、F03-T03）。
//!
//! 约束：纯领域计算，不直接执行文件 I/O，流式累计统计，输出风险样例默认遮盖原值。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::contract::is_valid_decimal_string;
use crate::tabular::{CellRawValue, TabularRow};

/// 预览采样默认行数上限（对齐 F03 与 D1-09）。
pub const PREVIEW_ROW_LIMIT: u64 = 200;
/// 每列保留的风险遮盖样例上限。
const MAX_MASKED_SAMPLES: usize = 5;

/// 剖析统计范围标记（严格区分采样、全量与取消后的不完整结果）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ProfileScope {
    SampledPreview { scanned_rows: u64, limit: u64 },
    FullScan { scanned_rows: u64 },
    PartialCancelled { scanned_rows: u64 },
}

impl ProfileScope {
    pub fn is_full(&self) -> bool {
        matches!(self, Self::FullScan { .. })
    }

    pub fn scanned_rows(&self) -> u64 {
        match *self {
            Self::SampledPreview { scanned_rows, .. }
            | Self::FullScan { scanned_rows }
            | Self::PartialCancelled { scanned_rows } => scanned_rows,
        }
    }
}

/// 剖析观察到的值形态类别。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObservedKind {
    IntegerLike,
    DecimalLike,
    PlainText,
    BooleanLike,
    IsoDate,
    AmbiguousDate,
    DateTimeSerial,
}

/// 遮盖后的风险样例（默认不泄露原始业务值）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RiskSample {
    pub logical_row: u64,
    pub physical_row: u64,
    pub risk_tag: String,
    pub masked_preview: String,
}

/// 单列流式剖析统计结果。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ColumnProfile {
    pub column_name: String,
    pub non_null_count: u64,
    pub null_count: u64,
    pub empty_string_count: u64,
    pub observed_kinds: BTreeMap<ObservedKind, u64>,
    pub has_mixed_types: bool,
    pub first_mixed_row: Option<u64>,
    pub leading_zero_count: u64,
    pub first_leading_zero_row: Option<u64>,
    pub format_risk_count: u64,
    pub ambiguous_date_count: u64,
    pub first_ambiguous_date_row: Option<u64>,
    pub min_text_len: Option<usize>,
    pub max_text_len: Option<usize>,
    pub min_numeric: Option<f64>,
    pub max_numeric: Option<f64>,
    pub masked_risk_samples: Vec<RiskSample>,
}

/// 整表剖析报告。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TableProfileReport {
    pub input_digest: String,
    pub parse_options_digest: String,
    pub scope: ProfileScope,
    pub blank_row_count: u64,
    pub columns: Vec<ColumnProfile>,
    /// 仅在预览模式下保留的前若干行数据（最多 `PREVIEW_ROW_LIMIT` 条）。
    pub preview_rows: Vec<TabularRow>,
}

/// 流式剖析累加器（恒定列数内存，不缓存整表全量行）。
pub struct StreamingProfiler {
    input_digest: String,
    parse_options_digest: String,
    preview_limit: Option<u64>,
    scanned_rows: u64,
    blank_row_count: u64,
    first_kind_per_col: Vec<Option<ObservedKind>>,
    columns: Vec<ColumnProfile>,
    preview_rows: Vec<TabularRow>,
}

impl StreamingProfiler {
    /// 创建流式剖析器。`preview_limit = Some(200)` 为采样预览，`None` 为全量扫描。
    pub fn new(
        column_names: &[String],
        input_digest: impl Into<String>,
        parse_options_digest: impl Into<String>,
        preview_limit: Option<u64>,
    ) -> Self {
        let columns = column_names
            .iter()
            .map(|name| ColumnProfile {
                column_name: name.clone(),
                non_null_count: 0,
                null_count: 0,
                empty_string_count: 0,
                observed_kinds: BTreeMap::new(),
                has_mixed_types: false,
                first_mixed_row: None,
                leading_zero_count: 0,
                first_leading_zero_row: None,
                format_risk_count: 0,
                ambiguous_date_count: 0,
                first_ambiguous_date_row: None,
                min_text_len: None,
                max_text_len: None,
                min_numeric: None,
                max_numeric: None,
                masked_risk_samples: Vec::new(),
            })
            .collect();

        Self {
            input_digest: input_digest.into(),
            parse_options_digest: parse_options_digest.into(),
            preview_limit,
            scanned_rows: 0,
            blank_row_count: 0,
            first_kind_per_col: vec![None; column_names.len()],
            columns,
            preview_rows: Vec::new(),
        }
    }

    /// 是否已达到预览上限（调用方可在达到时立即停止流式读取）。
    pub fn reached_limit(&self) -> bool {
        self.preview_limit
            .is_some_and(|limit| self.scanned_rows >= limit)
    }

    /// 喂入一条表格行并更新流式统计。
    pub fn push_row(&mut self, row: &TabularRow) {
        if self.reached_limit() {
            return;
        }
        self.scanned_rows += 1;
        if row.is_blank_row {
            self.blank_row_count += 1;
        }
        if self.preview_rows.len() < PREVIEW_ROW_LIMIT as usize {
            self.preview_rows.push(row.clone());
        }

        for (idx, cell) in row.cells.iter().enumerate() {
            let Some(col) = self.columns.get_mut(idx) else {
                continue;
            };
            match cell {
                CellRawValue::Null => {
                    col.null_count += 1;
                }
                CellRawValue::Text { value } => {
                    col.non_null_count += 1;
                    if value.is_empty() {
                        col.empty_string_count += 1;
                        continue;
                    }
                    let char_len = value.chars().count();
                    col.min_text_len = Some(col.min_text_len.map_or(char_len, |m| m.min(char_len)));
                    col.max_text_len = Some(col.max_text_len.map_or(char_len, |m| m.max(char_len)));

                    let has_leading_zero = has_leading_zero_digits(value);
                    if has_leading_zero {
                        col.leading_zero_count += 1;
                        if col.first_leading_zero_row.is_none() {
                            col.first_leading_zero_row = Some(row.logical_row);
                        }
                        push_masked_sample(
                            &mut col.masked_risk_samples,
                            row,
                            "leading_zero_text",
                            value,
                        );
                    }

                    let kind = classify_text_value(value);
                    if kind == ObservedKind::AmbiguousDate {
                        col.ambiguous_date_count += 1;
                        if col.first_ambiguous_date_row.is_none() {
                            col.first_ambiguous_date_row = Some(row.logical_row);
                        }
                        push_masked_sample(
                            &mut col.masked_risk_samples,
                            row,
                            "ambiguous_date",
                            value,
                        );
                    }
                    if matches!(kind, ObservedKind::IntegerLike | ObservedKind::DecimalLike) {
                        if let Ok(num) = value.parse::<f64>() {
                            if num.is_finite() {
                                col.min_numeric = Some(col.min_numeric.map_or(num, |m| m.min(num)));
                                col.max_numeric = Some(col.max_numeric.map_or(num, |m| m.max(num)));
                            }
                        }
                    }

                    record_observed_kind(col, &mut self.first_kind_per_col[idx], kind, row, value);
                }
                CellRawValue::Integer {
                    value,
                    leading_zero_format_risk,
                    ..
                } => {
                    col.non_null_count += 1;
                    let num = *value as f64;
                    col.min_numeric = Some(col.min_numeric.map_or(num, |m| m.min(num)));
                    col.max_numeric = Some(col.max_numeric.map_or(num, |m| m.max(num)));
                    if *leading_zero_format_risk {
                        col.format_risk_count += 1;
                        push_masked_sample(
                            &mut col.masked_risk_samples,
                            row,
                            "leading_zero_number_format",
                            &value.to_string(),
                        );
                    }
                    record_observed_kind(
                        col,
                        &mut self.first_kind_per_col[idx],
                        ObservedKind::IntegerLike,
                        row,
                        &value.to_string(),
                    );
                }
                CellRawValue::Number {
                    value_text,
                    leading_zero_format_risk,
                    ..
                } => {
                    col.non_null_count += 1;
                    if let Ok(num) = value_text.parse::<f64>() {
                        if num.is_finite() {
                            col.min_numeric = Some(col.min_numeric.map_or(num, |m| m.min(num)));
                            col.max_numeric = Some(col.max_numeric.map_or(num, |m| m.max(num)));
                        }
                    }
                    if *leading_zero_format_risk {
                        col.format_risk_count += 1;
                        push_masked_sample(
                            &mut col.masked_risk_samples,
                            row,
                            "leading_zero_number_format",
                            value_text,
                        );
                    }
                    record_observed_kind(
                        col,
                        &mut self.first_kind_per_col[idx],
                        ObservedKind::DecimalLike,
                        row,
                        value_text,
                    );
                }
                CellRawValue::Boolean { value } => {
                    col.non_null_count += 1;
                    record_observed_kind(
                        col,
                        &mut self.first_kind_per_col[idx],
                        ObservedKind::BooleanLike,
                        row,
                        &value.to_string(),
                    );
                }
                CellRawValue::DateTimeSerial { serial, .. } => {
                    col.non_null_count += 1;
                    record_observed_kind(
                        col,
                        &mut self.first_kind_per_col[idx],
                        ObservedKind::DateTimeSerial,
                        row,
                        &serial.to_string(),
                    );
                }
            }
        }
    }

    /// 结束剖析并产出带明确范围标记的报告（取消时绝不产出 `FullScan`）。
    pub fn finish(self, cancelled: bool) -> TableProfileReport {
        let scope = if cancelled {
            ProfileScope::PartialCancelled {
                scanned_rows: self.scanned_rows,
            }
        } else if let Some(limit) = self.preview_limit {
            ProfileScope::SampledPreview {
                scanned_rows: self.scanned_rows,
                limit,
            }
        } else {
            ProfileScope::FullScan {
                scanned_rows: self.scanned_rows,
            }
        };

        TableProfileReport {
            input_digest: self.input_digest,
            parse_options_digest: self.parse_options_digest,
            scope,
            blank_row_count: self.blank_row_count,
            columns: self.columns,
            preview_rows: self.preview_rows,
        }
    }
}

fn record_observed_kind(
    col: &mut ColumnProfile,
    first_kind: &mut Option<ObservedKind>,
    kind: ObservedKind,
    row: &TabularRow,
    raw_value: &str,
) {
    *col.observed_kinds.entry(kind).or_insert(0) += 1;
    match *first_kind {
        None => *first_kind = Some(kind),
        Some(prev) => {
            if !kinds_compatible(prev, kind) {
                col.has_mixed_types = true;
                if col.first_mixed_row.is_none() {
                    col.first_mixed_row = Some(row.logical_row);
                    push_masked_sample(&mut col.masked_risk_samples, row, "mixed_type", raw_value);
                }
            }
        }
    }
}

/// 整数与十进制数属于兼容数值族；文本与数值、或前导零文本与纯数值视为混合类型。
fn kinds_compatible(a: ObservedKind, b: ObservedKind) -> bool {
    if a == b {
        return true;
    }
    matches!(
        (a, b),
        (ObservedKind::IntegerLike, ObservedKind::DecimalLike)
            | (ObservedKind::DecimalLike, ObservedKind::IntegerLike)
    )
}

/// 判断字符串是否为形如 `"00123"` 的前导零纯数字串（长度 >= 2 且以 `'0'` 开头，不含小数点）。
pub fn has_leading_zero_digits(s: &str) -> bool {
    s.len() >= 2 && s.starts_with('0') && s.bytes().all(|b| b.is_ascii_digit())
}

/// 将原始文本单元格分类为观察形态（前导零纯数字串如 `"00123"` 显式归类为 `PlainText`，以便检出混合类型！）。
fn classify_text_value(s: &str) -> ObservedKind {
    if has_leading_zero_digits(s) {
        return ObservedKind::PlainText;
    }
    if s.eq_ignore_ascii_case("true") || s.eq_ignore_ascii_case("false") {
        return ObservedKind::BooleanLike;
    }
    if is_iso_date(s) {
        return ObservedKind::IsoDate;
    }
    if is_ambiguous_slash_or_dash_date(s) {
        return ObservedKind::AmbiguousDate;
    }
    if s.parse::<i64>().is_ok() {
        return ObservedKind::IntegerLike;
    }
    if is_valid_decimal_string(s) {
        return ObservedKind::DecimalLike;
    }
    ObservedKind::PlainText
}

fn is_iso_date(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b[0..4].iter().all(u8::is_ascii_digit)
        && b[5..7].iter().all(u8::is_ascii_digit)
        && b[8..10].iter().all(u8::is_ascii_digit)
}

/// 检测形如 `03/04/2026` 或 `03-04-2026`（月/日均可 <= 12）的歧义日期。
fn is_ambiguous_slash_or_dash_date(s: &str) -> bool {
    let sep = if s.contains('/') {
        '/'
    } else if s.contains('-') {
        '-'
    } else {
        return false;
    };
    let parts: Vec<&str> = s.split(sep).collect();
    if parts.len() != 3 {
        return false;
    }
    let (Ok(a), Ok(b), Ok(c)) = (
        parts[0].parse::<u32>(),
        parts[1].parse::<u32>(),
        parts[2].parse::<u32>(),
    ) else {
        return false;
    };
    // 例如 MM/DD/YYYY 或 DD/MM/YYYY 且首两段均在 1..=12
    parts[2].len() == 4
        && (1900..=2999).contains(&c)
        && (1..=12).contains(&a)
        && (1..=12).contains(&b)
        && a != b
}

/// 默认遮盖原值（保留类型与长度轮廓，不泄露真实货号或业务敏感值）。
pub fn mask_sample_value(raw: &str) -> String {
    let len = raw.chars().count();
    if len == 0 {
        return "<empty>".to_string();
    }
    if has_leading_zero_digits(raw) {
        return format!("0*({len}d)");
    }
    format!("<len:{len}>")
}

fn push_masked_sample(samples: &mut Vec<RiskSample>, row: &TabularRow, tag: &str, raw_value: &str) {
    if samples.len() >= MAX_MASKED_SAMPLES {
        return;
    }
    samples.push(RiskSample {
        logical_row: row.logical_row,
        physical_row: row.physical_start_row,
        risk_tag: tag.to_string(),
        masked_preview: mask_sample_value(raw_value),
    });
}
