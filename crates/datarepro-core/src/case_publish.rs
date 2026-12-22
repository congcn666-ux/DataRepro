//! 缺陷版反证与案例发布判定（D5-03）。
//!
//! 只有已知缺陷 B 精确复现指定差异，并且正向预期失败时，才允许发布。
//! 空断言和运行异常不能当作通过。

use thiserror::Error;

/// 一次缺陷版反证的观察结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReverseCheckObservation {
    pub execution_ok: bool,
    pub target_hit: bool,
    pub failed_positive_count: usize,
    pub positive_count: usize,
    pub forbidden_count: usize,
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum CasePublishError {
    #[error("案例缺少正向预期或禁止复发条件，空断言不能发布")]
    EmptyAssertions,
    #[error("缺陷版运行异常，不能发布")]
    ExecutionFailed,
    #[error("缺陷版未精确复现指定差异，不能发布")]
    TargetMiss,
    #[error("缺陷版正向预期未失败，不能发布")]
    PositivesNotFailed,
}

/// 判断反证结果是否允许发布。
pub fn allow_case_publish(obs: &ReverseCheckObservation) -> Result<(), CasePublishError> {
    if obs.positive_count == 0 || obs.forbidden_count == 0 {
        return Err(CasePublishError::EmptyAssertions);
    }
    if !obs.execution_ok {
        return Err(CasePublishError::ExecutionFailed);
    }
    if !obs.target_hit {
        return Err(CasePublishError::TargetMiss);
    }
    if obs.failed_positive_count != obs.positive_count {
        return Err(CasePublishError::PositivesNotFailed);
    }
    Ok(())
}
