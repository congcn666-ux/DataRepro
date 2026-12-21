//! DataRepro 应用服务层。
//!
//! 协调领域模型与基础设施端口，同时服务 CLI 与桌面入口。

use datarepro_core::{ExitCode, ProtocolVersions};
use serde::{Deserialize, Serialize};

/// 引擎运行时元信息，用于 CLI 与桌面端共用自检。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineInfo {
    pub name: String,
    pub version: String,
    pub protocols: ProtocolVersions,
}

/// 最小应用响应信封（D1-04 会扩展为完整命令信封）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandOutcome<T> {
    pub exit_code: ExitCode,
    pub summary: String,
    pub payload: T,
}

/// 查询当前引擎版本与协议基线。
pub fn engine_info() -> CommandOutcome<EngineInfo> {
    let info = EngineInfo {
        name: "datarepro".to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        protocols: ProtocolVersions::default(),
    };
    CommandOutcome {
        exit_code: ExitCode::Ok,
        summary: format!(
            "{} {} (project=v{}, adapter=v{}, case=v{})",
            info.name,
            info.version,
            info.protocols.project,
            info.protocols.adapter,
            info.protocols.case
        ),
        payload: info,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_info_reports_ok_and_v1_protocols() {
        let outcome = engine_info();
        assert_eq!(outcome.exit_code, ExitCode::Ok);
        assert_eq!(outcome.payload.name, "datarepro");
        assert_eq!(outcome.payload.protocols, ProtocolVersions::default());
        assert!(outcome.summary.contains("datarepro"));
    }
}
