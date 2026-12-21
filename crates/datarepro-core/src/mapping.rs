//! 字段映射候选建议与全量业务键唯一性/重复组统计（D1-10，覆盖 F03-T02）。

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::profiler::mask_sample_value;
use crate::tabular::{CellRawValue, TabularRow};

const MAX_KEY_SAMPLES: usize = 5;

/// 规范字段及其已确认别名定义。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CanonicalFieldDef {
    pub canonical_name: String,
    #[serde(default)]
    pub confirmed_aliases: Vec<String>,
}

/// 单个规范字段的映射匹配结论。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum MappingSuggestion {
    /// 精确匹配到规范名（唯一命中）。
    ExactCanonical {
        canonical_name: String,
        source_column: String,
    },
    /// 精确匹配到已确认别名（唯一命中）。
    ExactAlias {
        canonical_name: String,
        source_column: String,
        matched_alias: String,
    },
    /// 多列同时命中同一规范名或别名，必须由用户手工选择，禁止自动覆盖。
    RequiresManualChoice {
        canonical_name: String,
        candidate_columns: Vec<String>,
        reason: String,
    },
    /// 仅靠相似度给出模糊候选，必须显式确认。
    FuzzySuggestion {
        canonical_name: String,
        candidate_columns: Vec<String>,
    },
    /// 未找到候选匹配列。
    Unmatched { canonical_name: String },
}

/// 字段映射候选汇总报告。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldMappingReport {
    pub suggestions: Vec<MappingSuggestion>,
    pub unmapped_source_columns: Vec<String>,
    pub has_unresolved_conflicts: bool,
}

/// 根据规范字段目录和已确认别名，为源表列名生成映射建议。
///
/// 规则（对齐 F03 与 D1-10）：
/// 1. 优先精确匹配规范名（忽略首尾空白与 ASCII 大小写），次优先匹配已确认别名；
/// 2. 只要有两列及以上命中同一规范名/别名，一律标为 `RequiresManualChoice`，绝不自动猜测；
/// 3. 模糊包含/相似度匹配仅作为 `FuzzySuggestion` 提示，不自动激活。
pub fn suggest_field_mappings(
    source_columns: &[String],
    catalog: &[CanonicalFieldDef],
) -> FieldMappingReport {
    let mut suggestions = Vec::with_capacity(catalog.len());
    let mut claimed_sources = BTreeSet::new();
    let mut has_unresolved_conflicts = false;

    for def in catalog {
        let canon_norm = normalize_header(&def.canonical_name);
        let alias_norms: Vec<(String, String)> = def
            .confirmed_aliases
            .iter()
            .map(|a| (normalize_header(a), a.clone()))
            .collect();

        let mut exact_canon_hits = Vec::new();
        let mut exact_alias_hits: Vec<(String, String)> = Vec::new();

        for src in source_columns {
            let src_norm = normalize_header(src);
            if src_norm == canon_norm {
                exact_canon_hits.push(src.clone());
            } else if let Some((_, raw_alias)) = alias_norms.iter().find(|(an, _)| *an == src_norm)
            {
                exact_alias_hits.push((src.clone(), raw_alias.clone()));
            }
        }

        // 所有精确命中（规范名 + 已确认别名）若总计 >= 2，则存在一对多冲突，强制人工选择
        let total_exact: Vec<String> = exact_canon_hits
            .iter()
            .cloned()
            .chain(exact_alias_hits.iter().map(|(s, _)| s.clone()))
            .collect();

        if total_exact.len() > 1 {
            has_unresolved_conflicts = true;
            suggestions.push(MappingSuggestion::RequiresManualChoice {
                canonical_name: def.canonical_name.clone(),
                candidate_columns: total_exact,
                reason: format!(
                    "多列同时匹配规范字段 `{}` 或其别名，必须手工选择",
                    def.canonical_name
                ),
            });
            continue;
        }

        if let Some(col) = exact_canon_hits.into_iter().next() {
            claimed_sources.insert(col.clone());
            suggestions.push(MappingSuggestion::ExactCanonical {
                canonical_name: def.canonical_name.clone(),
                source_column: col,
            });
            continue;
        }

        if let Some((col, alias)) = exact_alias_hits.into_iter().next() {
            claimed_sources.insert(col.clone());
            suggestions.push(MappingSuggestion::ExactAlias {
                canonical_name: def.canonical_name.clone(),
                source_column: col,
                matched_alias: alias,
            });
            continue;
        }

        // 模糊匹配仅供建议
        let mut fuzzy_candidates = Vec::new();
        for src in source_columns {
            if claimed_sources.contains(src) {
                continue;
            }
            if is_fuzzy_column_match(src, &def.canonical_name, &def.confirmed_aliases) {
                fuzzy_candidates.push(src.clone());
            }
        }

        if !fuzzy_candidates.is_empty() {
            suggestions.push(MappingSuggestion::FuzzySuggestion {
                canonical_name: def.canonical_name.clone(),
                candidate_columns: fuzzy_candidates,
            });
        } else {
            suggestions.push(MappingSuggestion::Unmatched {
                canonical_name: def.canonical_name.clone(),
            });
        }
    }

    let unmapped_source_columns = source_columns
        .iter()
        .filter(|c| !claimed_sources.contains(*c))
        .cloned()
        .collect();

    FieldMappingReport {
        suggestions,
        unmapped_source_columns,
        has_unresolved_conflicts,
    }
}

fn normalize_header(s: &str) -> String {
    s.trim().to_ascii_lowercase()
}

fn is_fuzzy_column_match(src: &str, canonical: &str, aliases: &[String]) -> bool {
    let s = strip_separators(&normalize_header(src));
    if s.is_empty() {
        return false;
    }
    let targets = std::iter::once(canonical)
        .chain(aliases.iter().map(String::as_str))
        .map(|t| strip_separators(&normalize_header(t)));

    for t in targets {
        if t.len() >= 2 && (s.contains(&t) || t.contains(&s)) {
            return true;
        }
    }
    false
}

fn strip_separators(s: &str) -> String {
    s.chars()
        .filter(|c| !matches!(c, '_' | '-' | ' ' | '\t'))
        .collect()
}

/// 业务键唯一性判定结论（明确禁止将空表或采样表宣称为唯一性已证实）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UniquenessStatus {
    /// 全量非空扫描且零重复、零无效键，唯一性已证实。
    ProvenUnique,
    /// 发现重复键组或无效键，当前键不满足唯一性。
    HasDuplicatesOrInvalidKeys,
    /// 零数据行表：不得宣称唯一性已证实。
    EmptyTableNotProven,
    /// 仅采样或中途取消：不得宣称唯一性已证实。
    IncompleteScanNotProven,
}

/// 遮盖后的重复键组样例。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DuplicateGroupSample {
    pub masked_key: String,
    pub count: u64,
    pub sample_logical_rows: Vec<u64>,
}

/// 遮盖后的无效键行样例。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InvalidKeySample {
    pub logical_row: u64,
    pub physical_row: u64,
    pub reason: String,
}

/// 业务键全量统计结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyStatisticsReport {
    pub key_columns: Vec<String>,
    pub total_rows: u64,
    pub valid_key_rows: u64,
    pub distinct_valid_keys: u64,
    pub duplicate_group_count: u64,
    pub duplicate_row_count: u64,
    pub invalid_key_rows: u64,
    pub uniqueness_status: UniquenessStatus,
    pub duplicate_samples: Vec<DuplicateGroupSample>,
    pub invalid_samples: Vec<InvalidKeySample>,
}

/// 流式业务键统计器（按精确类型与长度界定构造无歧义复合键）。
pub struct KeyUniquenessAnalyzer {
    key_columns: Vec<String>,
    key_indices: Vec<usize>,
    total_rows: u64,
    invalid_key_rows: u64,
    invalid_samples: Vec<InvalidKeySample>,
    /// 编码键 -> (出现次数, 前若干逻辑行号, 遮盖展示键)
    seen: BTreeMap<String, (u64, Vec<u64>, String)>,
}

impl KeyUniquenessAnalyzer {
    /// 根据表头与用户选定的键列名构造统计器。
    pub fn new(headers: &[String], key_columns: &[String]) -> Result<Self, String> {
        if key_columns.is_empty() {
            return Err("业务键列不能为空".to_string());
        }
        let mut indices = Vec::with_capacity(key_columns.len());
        for kc in key_columns {
            let idx = headers
                .iter()
                .position(|h| h == kc)
                .ok_or_else(|| format!("业务键列 `{kc}` 不存在于表头中"))?;
            indices.push(idx);
        }
        Ok(Self {
            key_columns: key_columns.to_vec(),
            key_indices: indices,
            total_rows: 0,
            invalid_key_rows: 0,
            invalid_samples: Vec::new(),
            seen: BTreeMap::new(),
        })
    }

    /// 喂入一行数据进行全量键检测。
    pub fn push_row(&mut self, row: &TabularRow) {
        self.total_rows += 1;

        let mut encoded_parts = Vec::with_capacity(self.key_indices.len());
        let mut masked_parts = Vec::with_capacity(self.key_indices.len());

        for (pos, &col_idx) in self.key_indices.iter().enumerate() {
            let cell = row.cells.get(col_idx).unwrap_or(&CellRawValue::Null);
            match encode_key_component(cell) {
                Some((token, masked)) => {
                    encoded_parts.push(token);
                    masked_parts.push(masked);
                }
                None => {
                    self.invalid_key_rows += 1;
                    if self.invalid_samples.len() < MAX_KEY_SAMPLES {
                        self.invalid_samples.push(InvalidKeySample {
                            logical_row: row.logical_row,
                            physical_row: row.physical_start_row,
                            reason: format!("键列 `{}` 为空值或空文本", self.key_columns[pos]),
                        });
                    }
                    return;
                }
            }
        }

        let composite_token = encoded_parts.join("|");
        let masked_key = masked_parts.join(" + ");

        let entry = self
            .seen
            .entry(composite_token)
            .or_insert_with(|| (0, Vec::new(), masked_key));
        entry.0 += 1;
        if entry.1.len() < MAX_KEY_SAMPLES {
            entry.1.push(row.logical_row);
        }
    }

    /// 输出统计报告；仅当 `is_full_scan == true && total_rows > 0` 且零冲突时才可宣称唯一性已证实。
    pub fn finish(self, is_full_scan: bool) -> KeyStatisticsReport {
        let mut duplicate_group_count = 0u64;
        let mut duplicate_row_count = 0u64;
        let mut duplicate_samples = Vec::new();

        for (count, rows, masked_key) in self.seen.values() {
            if *count > 1 {
                duplicate_group_count += 1;
                duplicate_row_count += *count;
                if duplicate_samples.len() < MAX_KEY_SAMPLES {
                    duplicate_samples.push(DuplicateGroupSample {
                        masked_key: masked_key.clone(),
                        count: *count,
                        sample_logical_rows: rows.clone(),
                    });
                }
            }
        }

        let valid_key_rows = self.total_rows.saturating_sub(self.invalid_key_rows);
        let distinct_valid_keys = self.seen.len() as u64;

        let uniqueness_status = if !is_full_scan {
            UniquenessStatus::IncompleteScanNotProven
        } else if self.total_rows == 0 {
            UniquenessStatus::EmptyTableNotProven
        } else if duplicate_group_count > 0 || self.invalid_key_rows > 0 {
            UniquenessStatus::HasDuplicatesOrInvalidKeys
        } else {
            UniquenessStatus::ProvenUnique
        };

        KeyStatisticsReport {
            key_columns: self.key_columns,
            total_rows: self.total_rows,
            valid_key_rows,
            distinct_valid_keys,
            duplicate_group_count,
            duplicate_row_count,
            invalid_key_rows: self.invalid_key_rows,
            uniqueness_status,
            duplicate_samples,
            invalid_samples: self.invalid_samples,
        }
    }
}

/// 将单个单元格编码为带类型标签与长度界定的无歧义键片段；空值或空文本返回 None（无效键）。
fn encode_key_component(cell: &CellRawValue) -> Option<(String, String)> {
    match cell {
        CellRawValue::Null => None,
        CellRawValue::Text { value } => {
            if value.is_empty() {
                None
            } else {
                Some((
                    format!("T:{}:{}", value.len(), value),
                    mask_sample_value(value),
                ))
            }
        }
        CellRawValue::Integer { value, .. } => {
            let s = value.to_string();
            Some((format!("I:{}:{}", s.len(), s), mask_sample_value(&s)))
        }
        CellRawValue::Number { value_text, .. } => Some((
            format!("N:{}:{}", value_text.len(), value_text),
            mask_sample_value(value_text),
        )),
        CellRawValue::Boolean { value } => {
            let s = if *value { "true" } else { "false" };
            Some((format!("B:{}:{}", s.len(), s), "<bool>".to_string()))
        }
        CellRawValue::DateTimeSerial { serial, .. } => {
            let s = serial.to_string();
            Some((format!("D:{}:{}", s.len(), s), "<date>".to_string()))
        }
    }
}
