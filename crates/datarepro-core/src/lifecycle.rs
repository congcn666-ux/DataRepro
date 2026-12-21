//! 运行生命周期状态机与独立业务结论模型（D1-03）。
//!
//! 对齐 `docs/03.md` 第五节：
//! - 终态不可回写，重新运行必须创建新 `run_id`；
//! - 任务执行状态与业务结论分离，取消/中断/失败绝不输出绿色通过结论。

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// 任务执行状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    Queued,
    Preflight,
    Running,
    Publishing,
    Cancelling,
    Completed,
    Cancelled,
    Failed,
    Partial,
    Interrupted,
}

impl RunStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Preflight => "preflight",
            Self::Running => "running",
            Self::Publishing => "publishing",
            Self::Cancelling => "cancelling",
            Self::Completed => "completed",
            Self::Cancelled => "cancelled",
            Self::Failed => "failed",
            Self::Partial => "partial",
            Self::Interrupted => "interrupted",
        }
    }

    pub fn parse(s: &str) -> Result<Self, String> {
        match s {
            "queued" => Ok(Self::Queued),
            "preflight" => Ok(Self::Preflight),
            "running" => Ok(Self::Running),
            "publishing" => Ok(Self::Publishing),
            "cancelling" => Ok(Self::Cancelling),
            "completed" => Ok(Self::Completed),
            "cancelled" => Ok(Self::Cancelled),
            "failed" => Ok(Self::Failed),
            "partial" => Ok(Self::Partial),
            "interrupted" => Ok(Self::Interrupted),
            other => Err(format!("未知任务状态 `{other}`")),
        }
    }

    /// 是否已到达不可回写的终态。
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Completed | Self::Cancelled | Self::Failed | Self::Partial | Self::Interrupted
        )
    }

    /// 判断从当前状态迁移到目标状态是否合法。
    pub fn can_transition_to(self, next: Self) -> bool {
        if self.is_terminal() {
            return false;
        }
        match self {
            Self::Queued => matches!(
                next,
                Self::Preflight | Self::Cancelling | Self::Failed | Self::Interrupted
            ),
            Self::Preflight => matches!(
                next,
                Self::Running | Self::Cancelling | Self::Failed | Self::Interrupted
            ),
            Self::Running => matches!(
                next,
                Self::Publishing
                    | Self::Cancelling
                    | Self::Partial
                    | Self::Failed
                    | Self::Interrupted
            ),
            Self::Publishing => matches!(next, Self::Completed | Self::Failed | Self::Interrupted),
            Self::Cancelling => matches!(next, Self::Cancelled | Self::Failed | Self::Interrupted),
            Self::Completed
            | Self::Cancelled
            | Self::Failed
            | Self::Partial
            | Self::Interrupted => false,
        }
    }
}

/// 独立业务结论（异常优先于差异，差异优先于通过）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunOutcome {
    NotExecuted,
    Identical,
    AllowedChangesOnly,
    UnapprovedDifferences,
    Inconclusive,
    Error,
}

impl RunOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotExecuted => "not_executed",
            Self::Identical => "identical",
            Self::AllowedChangesOnly => "allowed_changes_only",
            Self::UnapprovedDifferences => "unapproved_differences",
            Self::Inconclusive => "inconclusive",
            Self::Error => "error",
        }
    }

    pub fn parse(s: &str) -> Result<Self, String> {
        match s {
            "not_executed" => Ok(Self::NotExecuted),
            "identical" => Ok(Self::Identical),
            "allowed_changes_only" => Ok(Self::AllowedChangesOnly),
            "unapproved_differences" => Ok(Self::UnapprovedDifferences),
            "inconclusive" => Ok(Self::Inconclusive),
            "error" => Ok(Self::Error),
            other => Err(format!("未知业务结论 `{other}`")),
        }
    }
}

/// 状态机迁移错误。
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum LifecycleError {
    #[error("终态 `{current:?}` 不可回写或迁移为 `{target:?}`，请新建运行")]
    TerminalImmutable {
        current: RunStatus,
        target: RunStatus,
    },
    #[error("非法状态迁移: `{current:?}` -> `{target:?}`")]
    InvalidTransition {
        current: RunStatus,
        target: RunStatus,
    },
    #[error("状态 `{status:?}` 禁止输出通过类结论 `{outcome:?}`")]
    InvalidOutcomeForStatus {
        status: RunStatus,
        outcome: RunOutcome,
    },
}

/// 校验一次状态与业务结论组合迁移是否合法。
pub fn validate_transition(
    current: RunStatus,
    target: RunStatus,
    outcome: RunOutcome,
) -> Result<(), LifecycleError> {
    if current.is_terminal() {
        return Err(LifecycleError::TerminalImmutable { current, target });
    }
    if !current.can_transition_to(target) {
        return Err(LifecycleError::InvalidTransition { current, target });
    }
    let forbids_green = matches!(
        target,
        RunStatus::Cancelled | RunStatus::Failed | RunStatus::Interrupted | RunStatus::Partial
    );
    if forbids_green
        && matches!(
            outcome,
            RunOutcome::Identical | RunOutcome::AllowedChangesOnly
        )
    {
        return Err(LifecycleError::InvalidOutcomeForStatus {
            status: target,
            outcome,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_states_reject_any_further_transition() {
        for terminal in [
            RunStatus::Completed,
            RunStatus::Cancelled,
            RunStatus::Failed,
            RunStatus::Partial,
            RunStatus::Interrupted,
        ] {
            assert!(terminal.is_terminal());
            let err = validate_transition(terminal, RunStatus::Running, RunOutcome::NotExecuted)
                .unwrap_err();
            assert!(matches!(err, LifecycleError::TerminalImmutable { .. }));
        }
    }

    #[test]
    fn cancelled_run_cannot_report_identical_outcome() {
        let err = validate_transition(
            RunStatus::Cancelling,
            RunStatus::Cancelled,
            RunOutcome::Identical,
        )
        .unwrap_err();
        assert!(matches!(
            err,
            LifecycleError::InvalidOutcomeForStatus { .. }
        ));
    }
}
