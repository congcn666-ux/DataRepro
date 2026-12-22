//! 修复版精简样本快速验证判定（D5-04）。
//!
//! 分别给出原目标、正向预期、额外变化和独立规则。
//! 快速范围即使全部通过，也只能写快速通过，不能写完整通过。

use serde::{Deserialize, Serialize};

use crate::candidate_verdict::CandidateVerdictKind;

/// 一次快速验证观察。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuickVerifyObservation {
    pub execution_ok: bool,
    pub target_kind: CandidateVerdictKind,
    pub failed_positive_count: usize,
    pub positive_count: usize,
    pub extra_change_count: usize,
    pub rule_failure_count: usize,
}

/// 快速验证结论。完整通过不在本范围出现。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuickVerifyConclusion {
    ExecutionFailed,
    OriginalIssueRemains,
    TargetGonePositivesFailed,
    ExtraChanges,
    RuleFailed,
    QuickPass,
}

/// 快速验证分项结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuickVerifyJudgment {
    pub conclusion: QuickVerifyConclusion,
    pub original_target: CandidateVerdictKind,
    pub positives_passed: bool,
    pub extra_change_count: usize,
    pub rule_failure_count: usize,
    pub scope: String,
    pub full_scope_executed: bool,
    pub full_pass: bool,
}

/// 按观察结果给出快速验证结论。全量未执行时不得写成完整通过。
pub fn judge_quick_verify(obs: &QuickVerifyObservation) -> QuickVerifyJudgment {
    let positives_passed =
        obs.positive_count > 0 && obs.failed_positive_count == 0 && obs.execution_ok;
    let conclusion = if !obs.execution_ok || obs.target_kind == CandidateVerdictKind::Unknown {
        QuickVerifyConclusion::ExecutionFailed
    } else if obs.target_kind == CandidateVerdictKind::Hit {
        QuickVerifyConclusion::OriginalIssueRemains
    } else if !positives_passed {
        QuickVerifyConclusion::TargetGonePositivesFailed
    } else if obs.extra_change_count > 0 {
        QuickVerifyConclusion::ExtraChanges
    } else if obs.rule_failure_count > 0 {
        QuickVerifyConclusion::RuleFailed
    } else {
        QuickVerifyConclusion::QuickPass
    };
    QuickVerifyJudgment {
        conclusion,
        original_target: obs.target_kind,
        positives_passed,
        extra_change_count: obs.extra_change_count,
        rule_failure_count: obs.rule_failure_count,
        scope: "quick".into(),
        full_scope_executed: false,
        full_pass: false,
    }
}
