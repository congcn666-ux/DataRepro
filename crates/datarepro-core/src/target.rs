//! 冻结组合差异目标（D4-02，覆盖 F09-T01、F09-T03）。
//!
//! 首版条件为合取。匹配只看业务键、变更类型、字段和必要前后值，
//! 不使用运行号、总行数、精简后的行号或执行耗时。

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::diff::{DiffItem, DiffKind};

/// 目标绑定。规则摘要或种子变化后必须重建。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TargetBinding {
    pub profile_digest: String,
    pub seed_digest: String,
}

/// 一条冻结条件。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TargetCondition {
    pub kind: DiffKind,
    pub key_token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left_canonical_value: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub right_canonical_value: Option<String>,
}

/// 已冻结的组合目标。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrozenTarget {
    pub binding: TargetBinding,
    pub conditions: Vec<TargetCondition>,
}

/// 合取判定结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TargetVerdict {
    Hit,
    Miss,
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum TargetError {
    #[error("至少选择一项缺失、新增或修改")]
    Empty,
    #[error("不能把 `{0}` 纳入目标")]
    UnsupportedKind(String),
    #[error("字段 `{0}` 已被忽略，不能纳入目标")]
    IgnoredField(String),
    #[error("修改条件必须指定字段")]
    MissingField,
    #[error("规则或种子已变化，必须重建目标")]
    BindingMismatch,
}

/// 从选中的差异项冻结目标。歧义、无效键、允许项和忽略字段会被拒绝。
pub fn freeze_target(
    selected: &[DiffItem],
    ignored_fields: &[String],
    binding: TargetBinding,
) -> Result<FrozenTarget, TargetError> {
    if selected.is_empty() {
        return Err(TargetError::Empty);
    }
    let mut conditions = Vec::with_capacity(selected.len());
    for item in selected {
        match item.kind {
            DiffKind::Missing | DiffKind::Added => {
                conditions.push(TargetCondition {
                    kind: item.kind,
                    key_token: item.key_token.clone(),
                    field: None,
                    left_canonical_value: None,
                    right_canonical_value: None,
                });
            }
            DiffKind::Modified => {
                let field = item.field.clone().ok_or(TargetError::MissingField)?;
                if ignored_fields.iter().any(|ignored| ignored == &field) {
                    return Err(TargetError::IgnoredField(field));
                }
                conditions.push(TargetCondition {
                    kind: DiffKind::Modified,
                    key_token: item.key_token.clone(),
                    field: Some(field),
                    left_canonical_value: item.left_canonical_value.clone(),
                    right_canonical_value: item.right_canonical_value.clone(),
                });
            }
            other => return Err(TargetError::UnsupportedKind(other.as_str().to_string())),
        }
    }
    Ok(FrozenTarget {
        binding,
        conditions,
    })
}

/// 在当前差异集上判定目标。额外无关差异不影响结论。
pub fn evaluate_target(
    target: &FrozenTarget,
    observed: &[DiffItem],
    current: &TargetBinding,
) -> Result<TargetVerdict, TargetError> {
    if target.binding != *current {
        return Err(TargetError::BindingMismatch);
    }
    let hit = target
        .conditions
        .iter()
        .all(|condition| observed.iter().any(|item| condition_holds(condition, item)));
    Ok(if hit {
        TargetVerdict::Hit
    } else {
        TargetVerdict::Miss
    })
}

fn condition_holds(condition: &TargetCondition, item: &DiffItem) -> bool {
    if item.kind != condition.kind || item.key_token != condition.key_token {
        return false;
    }
    match condition.kind {
        DiffKind::Missing | DiffKind::Added => true,
        DiffKind::Modified => {
            item.field == condition.field
                && item.left_canonical_value == condition.left_canonical_value
                && item.right_canonical_value == condition.right_canonical_value
        }
        _ => false,
    }
}
