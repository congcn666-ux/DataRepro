//! DataRepro 纯领域核心库。
//!
//! 约束：本包不依赖桌面框架、数据库、文件系统、网络、外部进程或系统时钟。

pub mod assertions;
pub mod baseline;
pub mod candidate_cache;
pub mod candidate_verdict;
pub mod canonical;
pub mod case_expect;
pub mod case_pack;
pub mod case_publish;
pub mod case_verify;
pub mod chunk_search;
pub mod contract;
pub mod diff;
pub mod lifecycle;
pub mod mapping;
pub mod prescreen;
pub mod profiler;
pub mod project;
pub mod reduce_budget;
pub mod reduce_events;
pub mod report;
pub mod row_recheck;
pub mod rules;
pub mod sanitize_copy;
pub mod sanitize_policy;
pub mod source_trace;
pub mod tabular;
pub mod target;

use serde::{Deserialize, Serialize};

/// 当前项目记录协议主版本。
pub const PROJECT_PROTOCOL_VERSION: u32 = 1;
/// 当前外部导入器适配器协议主版本。
pub const ADAPTER_PROTOCOL_VERSION: u32 = 1;
/// 当前回归案例协议主版本。
pub const CASE_PROTOCOL_VERSION: u32 = 1;

/// DataRepro 统一退出码（参见 docs/04.md 第五节）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum ExitCode {
    /// 0：完成且满足所请求的验收条件。
    Ok = 0,
    /// 1：确定的业务不通过（未批准差异、独立阻断规则失败等）。
    BusinessFailure = 1,
    /// 2：参数或输入不适用。
    InvalidInput = 2,
    /// 3：执行失败（导入失败、快照不完整、引擎异常等）。
    ExecutionError = 3,
    /// 4：结论不完整（预算用尽、行为不稳、结果歧义或被取消）。
    Incomplete = 4,
}

impl ExitCode {
    /// 转换为标准进程退出码。
    pub fn as_i32(self) -> i32 {
        self as i32
    }
}

/// 协议版本摘要。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProtocolVersions {
    pub project: u32,
    pub adapter: u32,
    pub case: u32,
}

impl Default for ProtocolVersions {
    fn default() -> Self {
        Self {
            project: PROJECT_PROTOCOL_VERSION,
            adapter: ADAPTER_PROTOCOL_VERSION,
            case: CASE_PROTOCOL_VERSION,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_codes_match_contract() {
        assert_eq!(ExitCode::Ok.as_i32(), 0);
        assert_eq!(ExitCode::BusinessFailure.as_i32(), 1);
        assert_eq!(ExitCode::InvalidInput.as_i32(), 2);
        assert_eq!(ExitCode::ExecutionError.as_i32(), 3);
        assert_eq!(ExitCode::Incomplete.as_i32(), 4);
    }

    #[test]
    fn default_protocol_versions_are_v1() {
        let versions = ProtocolVersions::default();
        assert_eq!(versions.project, 1);
        assert_eq!(versions.adapter, 1);
        assert_eq!(versions.case, 1);
    }
}
