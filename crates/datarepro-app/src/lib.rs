//! DataRepro 应用服务层。
//!
//! 协调领域模型与基础设施端口，同时服务 CLI 与桌面入口。

use datarepro_core::contract::{
    AdapterDiagnostics, ErrorCategory, NegotiatedVersion, ProtocolVersion,
};
use datarepro_core::{ExitCode, ProtocolVersions};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

/// 引擎运行时元信息，用于 CLI 与桌面端共用自检。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineInfo {
    pub name: String,
    pub version: String,
    pub protocols: ProtocolVersions,
}

/// 统一命令结果信封（对齐 docs/04.md 与 F16，CLI 机器模式与桌面桥接共用）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CommandEnvelope {
    pub protocol: NegotiatedVersion,
    pub request_id: String,
    pub command: String,
    pub ok: bool,
    pub exit_code: i32,
    pub exit_label: ExitCode,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<AdapterDiagnostics>,
}

impl CommandEnvelope {
    /// 构造成功结果信封。
    pub fn ok<T: Serialize>(
        command: impl Into<String>,
        summary: impl Into<String>,
        payload: &T,
    ) -> Self {
        let data = serde_json::to_value(payload).ok();
        Self {
            protocol: NegotiatedVersion(ProtocolVersion::v1()),
            request_id: format!("req_{}", Uuid::new_v4().simple()),
            command: command.into(),
            ok: true,
            exit_code: ExitCode::Ok.as_i32(),
            exit_label: ExitCode::Ok,
            summary: summary.into(),
            data,
            error: None,
        }
    }

    /// 构造带结构化数据与精确业务退出码（如 0/1/3/4）的结果信封。
    pub fn with_data_and_exit<T: Serialize>(
        command: impl Into<String>,
        exit_label: ExitCode,
        summary: impl Into<String>,
        payload: &T,
        error: Option<AdapterDiagnostics>,
    ) -> Self {
        let data = serde_json::to_value(payload).ok();
        Self {
            protocol: NegotiatedVersion(ProtocolVersion::v1()),
            request_id: format!("req_{}", Uuid::new_v4().simple()),
            command: command.into(),
            ok: exit_label == ExitCode::Ok,
            exit_code: exit_label.as_i32(),
            exit_label,
            summary: summary.into(),
            data,
            error,
        }
    }

    /// 构造带明确退出码与结构化诊断的失败信封。
    pub fn err(
        command: impl Into<String>,
        exit_label: ExitCode,
        category: ErrorCategory,
        summary: impl Into<String>,
        detail: Option<String>,
        retryable: bool,
    ) -> Self {
        let summary_str = summary.into();
        Self {
            protocol: NegotiatedVersion(ProtocolVersion::v1()),
            request_id: format!("req_{}", Uuid::new_v4().simple()),
            command: command.into(),
            ok: false,
            exit_code: exit_label.as_i32(),
            exit_label,
            summary: summary_str.clone(),
            data: None,
            error: Some(AdapterDiagnostics {
                category,
                message: summary_str,
                retryable,
                truncated_detail: detail,
            }),
        }
    }
}

/// 查询当前引擎版本与协议基线。
pub fn engine_info() -> CommandEnvelope {
    let info = EngineInfo {
        name: "datarepro".to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        protocols: ProtocolVersions::default(),
    };
    let summary = format!(
        "{} {} (project=v{}, adapter=v{}, case=v{})",
        info.name,
        info.version,
        info.protocols.project,
        info.protocols.adapter,
        info.protocols.case
    );
    CommandEnvelope::ok("version", summary, &info)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_info_reports_ok_and_v1_protocols() {
        let envelope = engine_info();
        assert!(envelope.ok);
        assert_eq!(envelope.exit_code, 0);
        assert_eq!(envelope.exit_label, ExitCode::Ok);
        assert_eq!(envelope.data.as_ref().unwrap()["name"], "datarepro");
        assert_eq!(envelope.data.as_ref().unwrap()["protocols"]["project"], 1);
    }

    #[test]
    fn error_envelope_carries_structured_category_and_exit_code() {
        let env = CommandEnvelope::err(
            "reduce",
            ExitCode::InvalidInput,
            ErrorCategory::InvalidInput,
            "命令 `reduce` 将在 M2（D4-11）开放",
            None,
            false,
        );
        assert!(!env.ok);
        assert_eq!(env.exit_code, 2);
        assert_eq!(env.error.unwrap().category, ErrorCategory::InvalidInput);
    }
}
