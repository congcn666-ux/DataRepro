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

/// 原件状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OriginalStatus {
    Present,
    Missing,
    SampleUsedAsOriginal,
}

/// 一次全量验证观察。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FullVerifyObservation {
    pub original: OriginalStatus,
    pub execution_ok: bool,
    pub commit_ok: bool,
    pub target_kind: CandidateVerdictKind,
    pub failed_positive_count: usize,
    pub baseline_failed_positive_count: usize,
    pub positive_count: usize,
    pub extra_change_count: usize,
    pub rule_failure_count: usize,
}

/// 全量验证结论。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FullVerifyConclusion {
    MissingOriginal,
    SampleUsedAsOriginal,
    CommitFailed,
    ExecutionFailed,
    OriginalIssueRemains,
    BothWrong,
    NewErrors,
    TargetGonePositivesFailed,
    RuleFailed,
    FullItemPass,
}

/// 全量验证分项结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FullVerifyJudgment {
    pub conclusion: FullVerifyConclusion,
    pub original: OriginalStatus,
    pub original_target: CandidateVerdictKind,
    pub positives_passed: bool,
    pub extra_change_count: usize,
    pub rule_failure_count: usize,
    pub full_scope_executed: bool,
}

/// 合并后的双范围结论。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CombinedVerifyConclusion {
    MissingOriginal,
    SampleUsedAsOriginal,
    CommitFailed,
    ExecutionFailed,
    OriginalIssueRemains,
    BothWrong,
    NewErrors,
    TargetGonePositivesFailed,
    ExtraChanges,
    RuleFailed,
    QuickPassOnly,
    FullPass,
}

/// 双范围合并结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CombinedVerifyJudgment {
    pub conclusion: CombinedVerifyConclusion,
    pub quick: QuickVerifyJudgment,
    pub full: FullVerifyJudgment,
    pub full_pass: bool,
}

/// 按原件、提交和对照结果给出全量分项结论。
pub fn judge_full_verify(obs: &FullVerifyObservation) -> FullVerifyJudgment {
    let positives_passed = obs.positive_count > 0
        && obs.failed_positive_count == 0
        && obs.execution_ok
        && obs.commit_ok;
    let conclusion = match obs.original {
        OriginalStatus::Missing => FullVerifyConclusion::MissingOriginal,
        OriginalStatus::SampleUsedAsOriginal => FullVerifyConclusion::SampleUsedAsOriginal,
        OriginalStatus::Present if !obs.commit_ok => FullVerifyConclusion::CommitFailed,
        OriginalStatus::Present
            if !obs.execution_ok || obs.target_kind == CandidateVerdictKind::Unknown =>
        {
            FullVerifyConclusion::ExecutionFailed
        }
        OriginalStatus::Present if obs.target_kind == CandidateVerdictKind::Hit => {
            FullVerifyConclusion::OriginalIssueRemains
        }
        OriginalStatus::Present
            if obs.baseline_failed_positive_count > 0 && obs.failed_positive_count > 0 =>
        {
            FullVerifyConclusion::BothWrong
        }
        OriginalStatus::Present if !positives_passed => {
            FullVerifyConclusion::TargetGonePositivesFailed
        }
        OriginalStatus::Present if obs.extra_change_count > 0 => FullVerifyConclusion::NewErrors,
        OriginalStatus::Present if obs.rule_failure_count > 0 => FullVerifyConclusion::RuleFailed,
        OriginalStatus::Present => FullVerifyConclusion::FullItemPass,
    };
    FullVerifyJudgment {
        conclusion,
        original: obs.original,
        original_target: obs.target_kind,
        positives_passed,
        extra_change_count: obs.extra_change_count,
        rule_failure_count: obs.rule_failure_count,
        full_scope_executed: obs.original == OriginalStatus::Present,
    }
}

/// 合并精简与全量两个分项。只有两项都通过才是完整通过。
pub fn merge_verify_scopes(
    quick: &QuickVerifyJudgment,
    full: &FullVerifyJudgment,
) -> CombinedVerifyJudgment {
    let conclusion = match full.conclusion {
        FullVerifyConclusion::MissingOriginal => CombinedVerifyConclusion::MissingOriginal,
        FullVerifyConclusion::SampleUsedAsOriginal => {
            CombinedVerifyConclusion::SampleUsedAsOriginal
        }
        FullVerifyConclusion::CommitFailed => CombinedVerifyConclusion::CommitFailed,
        FullVerifyConclusion::ExecutionFailed => CombinedVerifyConclusion::ExecutionFailed,
        FullVerifyConclusion::OriginalIssueRemains => {
            CombinedVerifyConclusion::OriginalIssueRemains
        }
        FullVerifyConclusion::BothWrong => CombinedVerifyConclusion::BothWrong,
        FullVerifyConclusion::NewErrors => CombinedVerifyConclusion::NewErrors,
        FullVerifyConclusion::TargetGonePositivesFailed => {
            CombinedVerifyConclusion::TargetGonePositivesFailed
        }
        FullVerifyConclusion::RuleFailed => CombinedVerifyConclusion::RuleFailed,
        FullVerifyConclusion::FullItemPass => match quick.conclusion {
            QuickVerifyConclusion::QuickPass => CombinedVerifyConclusion::FullPass,
            QuickVerifyConclusion::OriginalIssueRemains => {
                CombinedVerifyConclusion::OriginalIssueRemains
            }
            QuickVerifyConclusion::TargetGonePositivesFailed => {
                CombinedVerifyConclusion::TargetGonePositivesFailed
            }
            QuickVerifyConclusion::ExtraChanges => CombinedVerifyConclusion::ExtraChanges,
            QuickVerifyConclusion::RuleFailed => CombinedVerifyConclusion::RuleFailed,
            QuickVerifyConclusion::ExecutionFailed => CombinedVerifyConclusion::ExecutionFailed,
        },
    };
    let full_pass = conclusion == CombinedVerifyConclusion::FullPass
        && quick.conclusion == QuickVerifyConclusion::QuickPass
        && full.conclusion == FullVerifyConclusion::FullItemPass
        && full.full_scope_executed;
    CombinedVerifyJudgment {
        conclusion: if full.conclusion == FullVerifyConclusion::MissingOriginal
            && quick.conclusion == QuickVerifyConclusion::QuickPass
        {
            CombinedVerifyConclusion::MissingOriginal
        } else if !full.full_scope_executed
            && quick.conclusion == QuickVerifyConclusion::QuickPass
            && full.conclusion != FullVerifyConclusion::SampleUsedAsOriginal
        {
            CombinedVerifyConclusion::QuickPassOnly
        } else {
            conclusion
        },
        quick: quick.clone(),
        full: full.clone(),
        full_pass,
    }
}
