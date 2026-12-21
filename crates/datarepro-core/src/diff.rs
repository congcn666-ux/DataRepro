//! 跨版本差异分析纯领域引擎（D2-03 / D2-04 / D2-05）。
//!
//! 关键性质（对齐 docs/04.md、docs/06.md 与 F08）：
//! - 计数守恒：`total_rows == identical + allowed_only + modified + missing/added + ambiguous_side_rows + invalid_key_rows`；
//! - 歧义隔离：任一侧某键重复（`>= 2`），双方该键整组移入歧义区，绝不同时记为新增或缺失；
//! - 方向对称：对调左右两侧时，新增与缺失互换、前后值互换、相同与歧义组数守恒；
//! - 字段与键分离计数：一个键修改 3 个字段 -> 1 个修改键、3 条字段差异；允许项与未批准项分开统计。

use std::cmp::Ordering;
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::assertions::{compare_canonical_values, FieldComparisonOutcome};
use crate::canonical::{CanonicalValue, CompositeKey};
use crate::lifecycle::RunOutcome;
use crate::rules::{AllowedChangeRule, CompiledContract};

/// 单条差异项类别（运行内按此枚举序稳定排序）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffKind {
    /// 任一侧重复键导致的整组歧义（优先级最高）。
    AmbiguousGroup,
    /// 左侧无效键记录。
    InvalidKeyLeft,
    /// 右侧无效键记录。
    InvalidKeyRight,
    /// 仅基准侧（A/Left）存在。
    Missing,
    /// 仅待测侧（B/Right）存在。
    Added,
    /// 双方各一条但存在未批准字段差异。
    Modified,
    /// 命中明确允许规则的字段变更（仍保留原始差异证据）。
    AllowedChange,
}

impl DiffKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AmbiguousGroup => "ambiguous_group",
            Self::InvalidKeyLeft => "invalid_key_left",
            Self::InvalidKeyRight => "invalid_key_right",
            Self::Missing => "missing",
            Self::Added => "added",
            Self::Modified => "modified",
            Self::AllowedChange => "allowed_change",
        }
    }

    pub fn parse(s: &str) -> Result<Self, String> {
        match s {
            "ambiguous_group" => Ok(Self::AmbiguousGroup),
            "invalid_key_left" => Ok(Self::InvalidKeyLeft),
            "invalid_key_right" => Ok(Self::InvalidKeyRight),
            "missing" => Ok(Self::Missing),
            "added" => Ok(Self::Added),
            "modified" => Ok(Self::Modified),
            "allowed_change" => Ok(Self::AllowedChange),
            other => Err(format!("未知差异类别 `{other}`")),
        }
    }

    pub fn sort_rank(self) -> u8 {
        match self {
            Self::AmbiguousGroup => 0,
            Self::InvalidKeyLeft => 1,
            Self::InvalidKeyRight => 2,
            Self::Missing => 3,
            Self::Added => 4,
            Self::Modified => 5,
            Self::AllowedChange => 6,
        }
    }
}

/// 差异严重等级。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffSeverity {
    Inconclusive,
    Unapproved,
    Allowed,
}

/// 供流式归并消费的单条规范化快照记录切片。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MergeRecord {
    pub ordinal: u64,
    pub key_token: String,
    pub canonical_fields: BTreeMap<String, CanonicalValue>,
    pub raw_fields: BTreeMap<String, String>,
}

/// 同一业务键在一侧的整组记录（正常单键长度 1，重复键长度 >= 2）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyGroup {
    pub key_token: String,
    pub records: Vec<MergeRecord>,
}

/// 单条无效键行元数据。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InvalidKeyRecord {
    pub ordinal: u64,
    pub error: String,
}

/// 单条差异证据项。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffItem {
    /// 运行内稳定 ID（落盘时按固定排序号生成，排序或分页查询不改变）。
    pub diff_id: String,
    pub kind: DiffKind,
    pub severity: DiffSeverity,
    pub key_token: String,
    /// 字段级差异对应的规范列名；行级/组级差异为 None。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    /// 左侧关联的所有记录序号（歧义组可包含多个序号）。
    #[serde(default)]
    pub left_ordinals: Vec<u64>,
    /// 右侧关联的所有记录序号。
    #[serde(default)]
    pub right_ordinals: Vec<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left_value: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub right_value: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left_canonical_value: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub right_canonical_value: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matched_rule_id: Option<String>,
    pub detail: String,
}

/// 跨版本比对汇总计数（内置严格行数守恒检查）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffSummary {
    pub left_total_rows: u64,
    pub right_total_rows: u64,
    pub identical_keys: u64,
    pub allowed_only_keys: u64,
    pub modified_keys: u64,
    pub missing_keys: u64,
    pub added_keys: u64,
    pub ambiguous_groups: u64,
    pub ambiguous_left_rows: u64,
    pub ambiguous_right_rows: u64,
    pub left_invalid_key_rows: u64,
    pub right_invalid_key_rows: u64,
    pub modified_fields: u64,
    pub allowed_change_fields: u64,
    pub tolerance_passed_fields: u64,
    pub ignored_field_count: u64,
    pub ignored_field_comparisons: u64,
    pub left_blocking_assertion_failures: u64,
    pub right_blocking_assertion_failures: u64,
}

impl DiffSummary {
    /// 校验双方所有源记录均严格有去向（行数守恒恒等式）。
    pub fn verify_row_conservation(&self) -> Result<(), String> {
        let left_accounted = self.identical_keys
            + self.allowed_only_keys
            + self.modified_keys
            + self.missing_keys
            + self.ambiguous_left_rows
            + self.left_invalid_key_rows;
        if left_accounted != self.left_total_rows {
            return Err(format!(
                "左侧行数不守恒：总计 {}，各分区合计 {}",
                self.left_total_rows, left_accounted
            ));
        }

        let right_accounted = self.identical_keys
            + self.allowed_only_keys
            + self.modified_keys
            + self.added_keys
            + self.ambiguous_right_rows
            + self.right_invalid_key_rows;
        if right_accounted != self.right_total_rows {
            return Err(format!(
                "右侧行数不守恒：总计 {}，各分区合计 {}",
                self.right_total_rows, right_accounted
            ));
        }
        Ok(())
    }

    /// 推导出独立的业务结论（异常/不可判定优先于差异，差异优先于仅允许变化与一致）。
    pub fn derive_outcome(&self) -> RunOutcome {
        if self.ambiguous_groups > 0
            || self.left_invalid_key_rows > 0
            || self.right_invalid_key_rows > 0
        {
            return RunOutcome::Inconclusive;
        }
        if self.missing_keys > 0
            || self.added_keys > 0
            || self.modified_keys > 0
            || self.left_blocking_assertion_failures > 0
            || self.right_blocking_assertion_failures > 0
        {
            return RunOutcome::UnapprovedDifferences;
        }
        if self.allowed_only_keys > 0 {
            return RunOutcome::AllowedChangesOnly;
        }
        RunOutcome::Identical
    }
}

/// 纯领域双指针流式按键归并引擎（不要求把整表加载到内存，每次仅处理一对相邻键组）。
#[allow(clippy::too_many_arguments)]
pub fn merge_sorted_key_groups<LI, RI, E, F>(
    mut left_iter: LI,
    mut right_iter: RI,
    left_invalid: &[InvalidKeyRecord],
    right_invalid: &[InvalidKeyRecord],
    left_blocking_failures: u64,
    right_blocking_failures: u64,
    compiled: &CompiledContract,
    mut emit: F,
) -> Result<DiffSummary, E>
where
    LI: Iterator<Item = Result<KeyGroup, E>>,
    RI: Iterator<Item = Result<KeyGroup, E>>,
    F: FnMut(DiffItem) -> Result<(), E>,
{
    let mut summary = DiffSummary {
        ignored_field_count: compiled.ignored_set.len() as u64,
        left_blocking_assertion_failures: left_blocking_failures,
        right_blocking_assertion_failures: right_blocking_failures,
        ..Default::default()
    };

    // 1. 先单列无效键行（归入不可比区域，不参与键归并）
    for inv in left_invalid {
        summary.left_invalid_key_rows += 1;
        summary.left_total_rows += 1;
        emit(DiffItem {
            diff_id: String::new(),
            kind: DiffKind::InvalidKeyLeft,
            severity: DiffSeverity::Inconclusive,
            key_token: format!("__invalid_left_{}", inv.ordinal),
            field: None,
            left_ordinals: vec![inv.ordinal],
            right_ordinals: vec![],
            left_value: None,
            right_value: None,
            left_canonical_value: None,
            right_canonical_value: None,
            matched_rule_id: None,
            detail: inv.error.clone(),
        })?;
    }
    for inv in right_invalid {
        summary.right_invalid_key_rows += 1;
        summary.right_total_rows += 1;
        emit(DiffItem {
            diff_id: String::new(),
            kind: DiffKind::InvalidKeyRight,
            severity: DiffSeverity::Inconclusive,
            key_token: format!("__invalid_right_{}", inv.ordinal),
            field: None,
            left_ordinals: vec![],
            right_ordinals: vec![inv.ordinal],
            left_value: None,
            right_value: None,
            left_canonical_value: None,
            right_canonical_value: None,
            matched_rule_id: None,
            detail: inv.error.clone(),
        })?;
    }

    // 2. 按稳定键序双指针流式归并两侧键组
    let mut left_cur = left_iter.next().transpose()?;
    let mut right_cur = right_iter.next().transpose()?;

    while left_cur.is_some() || right_cur.is_some() {
        let cmp = match (&left_cur, &right_cur) {
            (Some(l), Some(r)) => l.key_token.cmp(&r.key_token),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => break,
        };

        match cmp {
            Ordering::Less => {
                let l = left_cur.take().unwrap();
                summary.left_total_rows += l.records.len() as u64;
                let left_ords: Vec<u64> = l.records.iter().map(|r| r.ordinal).collect();
                if l.records.len() > 1 {
                    // 仅左侧存在但自身重复 -> 归入歧义区，不得记为缺失
                    summary.ambiguous_groups += 1;
                    summary.ambiguous_left_rows += l.records.len() as u64;
                    emit(DiffItem {
                        diff_id: String::new(),
                        kind: DiffKind::AmbiguousGroup,
                        severity: DiffSeverity::Inconclusive,
                        key_token: l.key_token,
                        field: None,
                        left_ordinals: left_ords,
                        right_ordinals: vec![],
                        left_value: None,
                        right_value: None,
                        left_canonical_value: None,
                        right_canonical_value: None,
                        matched_rule_id: None,
                        detail: format!("左侧存在 {} 条重复键记录，移入歧义区", l.records.len()),
                    })?;
                } else {
                    summary.missing_keys += 1;
                    emit(DiffItem {
                        diff_id: String::new(),
                        kind: DiffKind::Missing,
                        severity: DiffSeverity::Unapproved,
                        key_token: l.key_token,
                        field: None,
                        left_ordinals: left_ords,
                        right_ordinals: vec![],
                        left_value: None,
                        right_value: None,
                        left_canonical_value: None,
                        right_canonical_value: None,
                        matched_rule_id: None,
                        detail: "仅基准侧存在该业务键，待测侧缺失".to_string(),
                    })?;
                }
                left_cur = left_iter.next().transpose()?;
            }
            Ordering::Greater => {
                let r = right_cur.take().unwrap();
                summary.right_total_rows += r.records.len() as u64;
                let right_ords: Vec<u64> = r.records.iter().map(|rec| rec.ordinal).collect();
                if r.records.len() > 1 {
                    // 仅右侧存在但自身重复 -> 归入歧义区，不得记为新增
                    summary.ambiguous_groups += 1;
                    summary.ambiguous_right_rows += r.records.len() as u64;
                    emit(DiffItem {
                        diff_id: String::new(),
                        kind: DiffKind::AmbiguousGroup,
                        severity: DiffSeverity::Inconclusive,
                        key_token: r.key_token,
                        field: None,
                        left_ordinals: vec![],
                        right_ordinals: right_ords,
                        left_value: None,
                        right_value: None,
                        left_canonical_value: None,
                        right_canonical_value: None,
                        matched_rule_id: None,
                        detail: format!("右侧存在 {} 条重复键记录，移入歧义区", r.records.len()),
                    })?;
                } else {
                    summary.added_keys += 1;
                    emit(DiffItem {
                        diff_id: String::new(),
                        kind: DiffKind::Added,
                        severity: DiffSeverity::Unapproved,
                        key_token: r.key_token,
                        field: None,
                        left_ordinals: vec![],
                        right_ordinals: right_ords,
                        left_value: None,
                        right_value: None,
                        left_canonical_value: None,
                        right_canonical_value: None,
                        matched_rule_id: None,
                        detail: "仅待测侧存在该业务键（新增）".to_string(),
                    })?;
                }
                right_cur = right_iter.next().transpose()?;
            }
            Ordering::Equal => {
                let l = left_cur.take().unwrap();
                let r = right_cur.take().unwrap();
                summary.left_total_rows += l.records.len() as u64;
                summary.right_total_rows += r.records.len() as u64;

                let left_ords: Vec<u64> = l.records.iter().map(|rec| rec.ordinal).collect();
                let right_ords: Vec<u64> = r.records.iter().map(|rec| rec.ordinal).collect();

                if l.records.len() > 1 || r.records.len() > 1 {
                    // F08-T03 / E04：任一侧重复 -> 双方整组移入歧义区，保留所有行引用，不自动配对
                    summary.ambiguous_groups += 1;
                    summary.ambiguous_left_rows += l.records.len() as u64;
                    summary.ambiguous_right_rows += r.records.len() as u64;
                    emit(DiffItem {
                        diff_id: String::new(),
                        kind: DiffKind::AmbiguousGroup,
                        severity: DiffSeverity::Inconclusive,
                        key_token: l.key_token,
                        field: None,
                        left_ordinals: left_ords,
                        right_ordinals: right_ords,
                        left_value: None,
                        right_value: None,
                        left_canonical_value: None,
                        right_canonical_value: None,
                        matched_rule_id: None,
                        detail: format!(
                            "同一业务键左侧 {} 条、右侧 {} 条，整组移入歧义区不自动配对",
                            l.records.len(),
                            r.records.len()
                        ),
                    })?;
                } else {
                    // 双方各恰 1 条：逐列按契约对比，区分未批准修改与允许变化
                    compare_matched_pair(
                        &l.key_token,
                        &l.records[0],
                        &r.records[0],
                        compiled,
                        &mut summary,
                        &mut emit,
                    )?;
                }

                left_cur = left_iter.next().transpose()?;
                right_cur = right_iter.next().transpose()?;
            }
        }
    }

    Ok(summary)
}

fn compare_matched_pair<E, F>(
    key_token: &str,
    left: &MergeRecord,
    right: &MergeRecord,
    compiled: &CompiledContract,
    summary: &mut DiffSummary,
    emit: &mut F,
) -> Result<(), E>
where
    F: FnMut(DiffItem) -> Result<(), E>,
{
    let mut unapproved_for_key = 0u64;
    let mut allowed_for_key = 0u64;

    for (field_name, spec) in &compiled.field_index {
        if compiled.ignored_set.contains(field_name) {
            summary.ignored_field_comparisons += 1;
            continue;
        }
        let lval = left
            .canonical_fields
            .get(field_name)
            .unwrap_or(&CanonicalValue::Missing);
        let rval = right
            .canonical_fields
            .get(field_name)
            .unwrap_or(&CanonicalValue::Missing);

        match compare_canonical_values(lval, rval, spec) {
            FieldComparisonOutcome::ExactEqual => {}
            FieldComparisonOutcome::WithinTolerance { .. } => {
                summary.tolerance_passed_fields += 1;
            }
            FieldComparisonOutcome::Different {
                left_value,
                right_value,
                abs_diff,
            } => {
                let raw_l = left
                    .raw_fields
                    .get(field_name)
                    .cloned()
                    .unwrap_or_else(|| left_value.clone());
                let raw_r = right
                    .raw_fields
                    .get(field_name)
                    .cloned()
                    .unwrap_or_else(|| right_value.clone());

                if let Some(rule) = find_matching_allowed_rule(
                    &compiled.contract.allowed_changes,
                    field_name,
                    key_token,
                ) {
                    allowed_for_key += 1;
                    summary.allowed_change_fields += 1;
                    emit(DiffItem {
                        diff_id: String::new(),
                        kind: DiffKind::AllowedChange,
                        severity: DiffSeverity::Allowed,
                        key_token: key_token.to_string(),
                        field: Some(field_name.clone()),
                        left_ordinals: vec![left.ordinal],
                        right_ordinals: vec![right.ordinal],
                        left_value: Some(raw_l),
                        right_value: Some(raw_r),
                        left_canonical_value: Some(left_value),
                        right_canonical_value: Some(right_value),
                        matched_rule_id: Some(rule.rule_id.clone()),
                        detail: format!(
                            "命中允许变化规则 `{}`（修订 {}）：{}",
                            rule.rule_id, rule.revision, rule.reason
                        ),
                    })?;
                } else {
                    unapproved_for_key += 1;
                    summary.modified_fields += 1;
                    let diff_hint = abs_diff
                        .map(|d| format!("（绝对差 {d}）"))
                        .unwrap_or_default();
                    emit(DiffItem {
                        diff_id: String::new(),
                        kind: DiffKind::Modified,
                        severity: DiffSeverity::Unapproved,
                        key_token: key_token.to_string(),
                        field: Some(field_name.clone()),
                        left_ordinals: vec![left.ordinal],
                        right_ordinals: vec![right.ordinal],
                        left_value: Some(raw_l),
                        right_value: Some(raw_r),
                        left_canonical_value: Some(left_value),
                        right_canonical_value: Some(right_value),
                        matched_rule_id: None,
                        detail: format!("字段 `{field_name}` 存在未批准差异{diff_hint}"),
                    })?;
                }
            }
        }
    }

    if unapproved_for_key > 0 {
        summary.modified_keys += 1;
    } else if allowed_for_key > 0 {
        summary.allowed_only_keys += 1;
    } else {
        summary.identical_keys += 1;
    }

    Ok(())
}

fn find_matching_allowed_rule<'a>(
    rules: &'a [AllowedChangeRule],
    field: &str,
    key_token: &str,
) -> Option<&'a AllowedChangeRule> {
    let decoded = CompositeKey::decode_component_values(key_token);
    rules.iter().find(|r| {
        if r.field != field {
            return false;
        }
        match r.key_scope.as_deref() {
            None | Some("") => true,
            Some(scope) => {
                if key_token == scope {
                    return true;
                }
                if let Some(parts) = &decoded {
                    if parts.len() == 1 && parts[0] == scope {
                        return true;
                    }
                    if parts.join("|") == scope {
                        return true;
                    }
                }
                false
            }
        }
    })
}
