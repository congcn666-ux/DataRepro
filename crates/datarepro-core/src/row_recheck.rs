//! 逐行复检与稳定复现判定（D4-09，覆盖 F10-T01）。
//!
//! 对最佳样本逐行试删。能删则收缩并重新开始。单删出现未知不能宣称最小。
//! 最终两轮独立重放分开给出稳定复现结论。漂移不能出具稳定案例。

use serde::{Deserialize, Serialize};

use crate::candidate_verdict::CandidateVerdictKind;

/// 一次单删判定。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SingleDeleteTrial {
    pub removed_row: u64,
    pub remaining_rows: Vec<u64>,
    pub verdict: CandidateVerdictKind,
    pub accepted: bool,
}

/// 逐行最小性结论。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MinimalityKind {
    Confirmed,
    Unconfirmed,
}

/// 逐行复检结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RowRecheckResult {
    pub best_rows: Vec<u64>,
    pub trials: Vec<SingleDeleteTrial>,
    pub minimality: MinimalityKind,
    pub reason: String,
}

/// 稳定复现结论。与逐行最小性分开记录。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StabilityKind {
    Stable,
    Drift,
    Unknown,
}

/// 两轮独立重放观察。
#[derive(Debug, Clone, Copy)]
pub struct ReplayObservation {
    pub first: CandidateVerdictKind,
    pub second: CandidateVerdictKind,
    pub fields_stable: bool,
}

/// 稳定复现判定结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StabilityDecision {
    pub kind: StabilityKind,
    pub stable_case_allowed: bool,
    pub reason: String,
}

/// 对当前最佳行集逐行试删。命中则采用更短序列并重新开始。
pub fn recheck_rows<F>(initial: &[u64], mut judge: F) -> RowRecheckResult
where
    F: FnMut(&[u64]) -> CandidateVerdictKind,
{
    let mut best = initial.to_vec();
    let mut trials = Vec::new();
    let limit = best.len().saturating_mul(best.len()).saturating_add(8);
    let mut steps = 0_usize;

    loop {
        steps += 1;
        if steps > limit {
            return RowRecheckResult {
                best_rows: best,
                trials,
                minimality: MinimalityKind::Unconfirmed,
                reason: "逐行复检超过步数上限，最小性未确认".into(),
            };
        }

        let mut accepted = false;
        let mut saw_unknown = false;
        let snapshot = best.clone();
        for row in &snapshot {
            let remaining: Vec<u64> = snapshot
                .iter()
                .copied()
                .filter(|item| item != row)
                .collect();
            let verdict = judge(&remaining);
            let hit = verdict == CandidateVerdictKind::Hit;
            trials.push(SingleDeleteTrial {
                removed_row: *row,
                remaining_rows: remaining.clone(),
                verdict,
                accepted: hit,
            });
            if verdict == CandidateVerdictKind::Unknown {
                saw_unknown = true;
            }
            if hit {
                best = remaining;
                accepted = true;
                break;
            }
        }
        if accepted {
            continue;
        }
        if saw_unknown {
            return RowRecheckResult {
                best_rows: best,
                trials,
                minimality: MinimalityKind::Unconfirmed,
                reason: "单删出现未知，不能宣称逐行最小".into(),
            };
        }
        return RowRecheckResult {
            best_rows: best,
            trials,
            minimality: MinimalityKind::Confirmed,
            reason: "再删任一行均未命中，逐行最小性已确认".into(),
        };
    }
}

/// 两轮都命中且字段稳定才允许出具稳定案例。
pub fn decide_stability(observation: &ReplayObservation) -> StabilityDecision {
    if observation.first == CandidateVerdictKind::Unknown
        || observation.second == CandidateVerdictKind::Unknown
    {
        return StabilityDecision {
            kind: StabilityKind::Unknown,
            stable_case_allowed: false,
            reason: "最终重放结论未知，不能出具稳定案例".into(),
        };
    }
    if !observation.fields_stable || observation.first != observation.second {
        return StabilityDecision {
            kind: StabilityKind::Drift,
            stable_case_allowed: false,
            reason: "最终结果漂移，不能出具稳定案例".into(),
        };
    }
    if observation.first != CandidateVerdictKind::Hit {
        return StabilityDecision {
            kind: StabilityKind::Drift,
            stable_case_allowed: false,
            reason: "最终重放未两轮命中，不能出具稳定案例".into(),
        };
    }
    StabilityDecision {
        kind: StabilityKind::Stable,
        stable_case_allowed: true,
        reason: "磁盘样本两轮命中且字段稳定".into(),
    }
}
