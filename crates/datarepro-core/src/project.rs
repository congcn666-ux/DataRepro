//! 项目与任务管理的纯领域模型（F01）。

use serde::{Deserialize, Serialize};

/// 项目索引当前支持的最高格式版本。
pub const CURRENT_PROJECT_SCHEMA_VERSION: u32 = 1;

/// 项目工作模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectMode {
    /// 仅比较两份已有结果快照，不调用外部导入器。
    SnapshotOnly,
    /// 通过受信任外部导入器执行双版本导入并支持自动约简。
    DualImport,
}

impl ProjectMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SnapshotOnly => "snapshot_only",
            Self::DualImport => "dual_import",
        }
    }

    pub fn parse(s: &str) -> Result<Self, String> {
        match s {
            "snapshot_only" => Ok(Self::SnapshotOnly),
            "dual_import" => Ok(Self::DualImport),
            other => Err(format!("未知项目模式 `{other}`")),
        }
    }
}

/// 源文件副本保留策略。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RetentionPolicy {
    /// 工作期间保留，用户清理时可移除非案例引用副本。
    WorkSession,
    /// 长期保留副本直至用户显式删除。
    KeepUntilCleaned,
}

impl RetentionPolicy {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::WorkSession => "work_session",
            Self::KeepUntilCleaned => "keep_until_cleaned",
        }
    }

    pub fn parse(s: &str) -> Result<Self, String> {
        match s {
            "work_session" => Ok(Self::WorkSession),
            "keep_until_cleaned" => Ok(Self::KeepUntilCleaned),
            other => Err(format!("未知保留策略 `{other}`")),
        }
    }
}

/// 项目元信息（项目名可修改，独立 `project_id` 永远作为主键）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectMeta {
    pub project_id: String,
    pub name: String,
    pub mode: ProjectMode,
    pub retention_policy: RetentionPolicy,
    pub schema_version: u32,
    pub created_at: String,
    pub updated_at: String,
}

/// 轻量运行摘要（用于项目历史列表与隔离验收）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunSummaryRecord {
    pub run_id: String,
    pub project_id: String,
    pub parent_run_id: Option<String>,
    pub mode: ProjectMode,
    pub profile_id: Option<String>,
    pub profile_revision: Option<u32>,
    pub status: String,
    pub outcome: String,
    pub archived: bool,
    pub created_at: String,
}
