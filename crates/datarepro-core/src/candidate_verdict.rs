//! 候选三态判定（D4-04，覆盖 F10-T02）。
//!
//! 两边提交均有效且组合目标成立才算命中。明确缺条件才算未命中。
//! 调度失败、超时、取消、相关歧义、不可比键和漂移一律未知，不得用另一种异常替代原故障。

use serde::{Deserialize, Serialize};

use crate::diff::{DiffItem, DiffKind};
use crate::target::{evaluate_target, FrozenTarget, TargetBinding, TargetVerdict};

/// 单侧导入结果。只有 Valid 才能进入目标合取。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SideRunStatus {
    Valid,
    Failed { reason: String },
    Timeout { reason: String },
    Cancelled { reason: String },
}

/// 一次候选观察。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CandidateObservation<'a> {
    pub left: SideRunStatus,
    pub right: SideRunStatus,
    pub diffs: &'a [DiffItem],
    pub binding: TargetBinding,
    pub drifted: bool,
}

/// 三态结论。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CandidateVerdictKind {
    Hit,
    Miss,
    Unknown,
}

/// 带原因的三态判定。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CandidateVerdict {
    pub kind: CandidateVerdictKind,
    pub reason: String,
}

/// 判定一个候选。未知优先于未命中，避免把失败运行当成目标消失。
pub fn judge_candidate(
    target: &FrozenTarget,
    observation: &CandidateObservation<'_>,
) -> CandidateVerdict {
    if observation.drifted {
        return unknown("候选运行出现漂移，不能判定目标");
    }
    if target.binding != observation.binding {
        return unknown("规则或种子已变化，必须重建目标");
    }
    if let Some(reason) = side_unknown("左侧", &observation.left) {
        return unknown(reason);
    }
    if let Some(reason) = side_unknown("右侧", &observation.right) {
        return unknown(reason);
    }
    if let Some(reason) = incomparable_target_key(target, observation.diffs) {
        return unknown(reason);
    }
    match evaluate_target(target, observation.diffs, &observation.binding) {
        Ok(TargetVerdict::Hit) => CandidateVerdict {
            kind: CandidateVerdictKind::Hit,
            reason: "两边提交有效且组合目标成立".into(),
        },
        Ok(TargetVerdict::Miss) => CandidateVerdict {
            kind: CandidateVerdictKind::Miss,
            reason: "两边提交有效，但至少一项冻结条件不成立".into(),
        },
        Err(_) => unknown("规则或种子已变化，必须重建目标"),
    }
}

fn side_unknown(label: &str, status: &SideRunStatus) -> Option<String> {
    match status {
        SideRunStatus::Valid => None,
        SideRunStatus::Failed { reason } => Some(format!("{label}导入失败，结论未知: {reason}")),
        SideRunStatus::Timeout { reason } => Some(format!("{label}导入超时，结论未知: {reason}")),
        SideRunStatus::Cancelled { reason } => Some(format!("{label}导入取消，结论未知: {reason}")),
    }
}

fn incomparable_target_key(target: &FrozenTarget, diffs: &[DiffItem]) -> Option<String> {
    for condition in &target.conditions {
        if diffs.iter().any(|item| {
            item.key_token == condition.key_token
                && matches!(
                    item.kind,
                    DiffKind::AmbiguousGroup | DiffKind::InvalidKeyLeft | DiffKind::InvalidKeyRight
                )
        }) {
            return Some(format!(
                "目标键 `{}` 不可比较，结论未知",
                condition.key_token
            ));
        }
    }
    None
}

fn unknown(reason: impl Into<String>) -> CandidateVerdict {
    CandidateVerdict {
        kind: CandidateVerdictKind::Unknown,
        reason: reason.into(),
    }
}
