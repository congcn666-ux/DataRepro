//! SQLite 项目索引存储、目录边界校验与可回滚版本迁移（D1-01）。
//!
//! 遵循 ADR-03：
//! - 使用 bundled SQLite（不依赖系统安装）；
//! - 每个 `ProjectStore` 持有独立连接，不跨线程共享同一 `Connection`；
//! - 非空陌生目录拒绝覆盖，已有项目目录拒绝重复初始化；
//! - 任何 schema 迁移前先完整备份数据库文件并在显式事务中执行，失败回滚保持旧库可读。

use std::fs;
use std::path::{Path, PathBuf};

use chrono::Utc;
use datarepro_core::project::{
    ProjectMeta, ProjectMode, RetentionPolicy, RunSummaryRecord, CURRENT_PROJECT_SCHEMA_VERSION,
};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

pub const PROJECT_DB_FILENAME: &str = "project.sqlite";
pub const PROJECT_MARKER_FILENAME: &str = ".datarepro-project.json";

const PROJECT_SUBDIRS: [&str; 5] = ["inputs", "runs", "work", "cases", "exports"];

/// 项目存储错误分类。
#[derive(Debug, Error)]
pub enum ProjectStoreError {
    #[error("目录已是 DataRepro 项目，请直接打开而非覆盖: {0}")]
    AlreadyInitialized(PathBuf),
    #[error("拒绝覆盖非空陌生目录（建议指定空目录或专用子目录）: {0}")]
    ForeignNonEmptyDirectory(PathBuf),
    #[error("指定目录不是有效的 DataRepro 项目（缺少项目索引）: {0}")]
    NotAProject(PathBuf),
    #[error("项目格式版本 v{found} 高于当前引擎支持的最高版本 v{supported}")]
    UnsupportedSchemaVersion { found: u32, supported: u32 },
    #[error("项目元数据损坏或不一致: {0}")]
    CorruptedMetadata(String),
    #[error("数据库迁移失败（已保留备份 {backup_path} 并回滚）: {reason}")]
    MigrationFailed {
        backup_path: PathBuf,
        reason: String,
    },
    #[error("I/O 错误: {0}")]
    Io(#[from] std::io::Error),
    #[error("SQLite 错误: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("JSON 错误: {0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ProjectMarker {
    project_id: String,
    schema_version: u32,
    created_at: String,
}

/// 迁移执行回调类型。
pub type MigrationFn<'a> = Box<dyn Fn(&rusqlite::Transaction<'_>) -> Result<(), String> + 'a>;

/// 单步 schema 迁移定义。
pub struct MigrationStep<'a> {
    pub from_version: u32,
    pub to_version: u32,
    pub description: &'a str,
    pub apply: MigrationFn<'a>,
}

/// 单个项目目录的索引存储句柄。
pub struct ProjectStore {
    root: PathBuf,
    db_path: PathBuf,
    conn: Connection,
}

impl ProjectStore {
    /// 在指定目录创建全新项目。
    ///
    /// - 目录不存在：自动创建目录与标准子目录；
    /// - 目录存在且为空：正常初始化；
    /// - 目录已含项目索引：返回 `AlreadyInitialized`；
    /// - 目录非空且含陌生文件：返回 `ForeignNonEmptyDirectory` 且不修改任何陌生文件。
    pub fn create(
        root: impl AsRef<Path>,
        name: &str,
        mode: ProjectMode,
        retention_policy: RetentionPolicy,
    ) -> Result<(Self, ProjectMeta), ProjectStoreError> {
        let root = root.as_ref().to_path_buf();
        if name.trim().is_empty() {
            return Err(ProjectStoreError::CorruptedMetadata(
                "项目名称不能为空".to_string(),
            ));
        }

        if root.exists() {
            if !root.is_dir() {
                return Err(ProjectStoreError::ForeignNonEmptyDirectory(root));
            }
            if root.join(PROJECT_DB_FILENAME).exists()
                || root.join(PROJECT_MARKER_FILENAME).exists()
            {
                return Err(ProjectStoreError::AlreadyInitialized(root));
            }
            let mut entries = fs::read_dir(&root)?;
            if entries.next().transpose()?.is_some() {
                return Err(ProjectStoreError::ForeignNonEmptyDirectory(root));
            }
        } else {
            fs::create_dir_all(&root)?;
        }

        for sub in PROJECT_SUBDIRS {
            fs::create_dir_all(root.join(sub))?;
        }

        let db_path = root.join(PROJECT_DB_FILENAME);
        let mut conn = Connection::open(&db_path)?;
        configure_connection(&conn)?;

        let now = Utc::now().to_rfc3339();
        let project_id = format!("prj_{}", Uuid::new_v4().simple());

        let tx = conn.transaction()?;
        init_v1_schema(&tx)?;
        tx.execute(
            "INSERT INTO project_meta (project_id, name, mode, retention_policy, schema_version, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                project_id,
                name.trim(),
                mode.as_str(),
                retention_policy.as_str(),
                CURRENT_PROJECT_SCHEMA_VERSION,
                now,
                now,
            ],
        )?;
        tx.execute(
            "INSERT INTO schema_migrations (version, description, applied_at, backup_path)
             VALUES (?1, ?2, ?3, NULL)",
            params![CURRENT_PROJECT_SCHEMA_VERSION, "initial v1 schema", now],
        )?;
        tx.pragma_update(None, "user_version", CURRENT_PROJECT_SCHEMA_VERSION)?;
        tx.commit()?;

        let marker = ProjectMarker {
            project_id: project_id.clone(),
            schema_version: CURRENT_PROJECT_SCHEMA_VERSION,
            created_at: now.clone(),
        };
        fs::write(
            root.join(PROJECT_MARKER_FILENAME),
            serde_json::to_vec_pretty(&marker)?,
        )?;

        let store = Self {
            root,
            db_path,
            conn,
        };
        let meta = store.meta()?;
        Ok((store, meta))
    }

    /// 打开已有项目目录，校验标记与格式版本。
    pub fn open(root: impl AsRef<Path>) -> Result<(Self, ProjectMeta), ProjectStoreError> {
        let root = root.as_ref().to_path_buf();
        let db_path = root.join(PROJECT_DB_FILENAME);
        let marker_path = root.join(PROJECT_MARKER_FILENAME);
        if !db_path.exists() || !marker_path.exists() {
            return Err(ProjectStoreError::NotAProject(root));
        }

        let marker_raw = fs::read_to_string(&marker_path)?;
        let marker: ProjectMarker = serde_json::from_str(&marker_raw)?;
        if marker.schema_version > CURRENT_PROJECT_SCHEMA_VERSION {
            return Err(ProjectStoreError::UnsupportedSchemaVersion {
                found: marker.schema_version,
                supported: CURRENT_PROJECT_SCHEMA_VERSION,
            });
        }

        let conn = Connection::open(&db_path)?;
        configure_connection(&conn)?;

        let db_version: u32 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if db_version > CURRENT_PROJECT_SCHEMA_VERSION {
            return Err(ProjectStoreError::UnsupportedSchemaVersion {
                found: db_version,
                supported: CURRENT_PROJECT_SCHEMA_VERSION,
            });
        }

        let store = Self {
            root,
            db_path,
            conn,
        };
        let meta = store.meta()?;
        if meta.project_id != marker.project_id {
            return Err(ProjectStoreError::CorruptedMetadata(format!(
                "项目标记 ID({}) 与数据库 ID({}) 不一致",
                marker.project_id, meta.project_id
            )));
        }
        Ok((store, meta))
    }

    /// 项目根目录。
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// SQLite 文件路径。
    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    /// 供同 crate 后续存储模块（D1-02 / D1-03）复用的底层连接。
    pub fn connection(&self) -> &Connection {
        &self.conn
    }

    /// 可变连接引用（用于显式事务）。
    pub fn connection_mut(&mut self) -> &mut Connection {
        &mut self.conn
    }

    /// 读取当前项目元数据。
    pub fn meta(&self) -> Result<ProjectMeta, ProjectStoreError> {
        let row = self.conn.query_row(
            "SELECT project_id, name, mode, retention_policy, schema_version, created_at, updated_at
             FROM project_meta LIMIT 1",
            [],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, u32>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                ))
            },
        )?;
        Ok(ProjectMeta {
            project_id: row.0,
            name: row.1,
            mode: ProjectMode::parse(&row.2).map_err(ProjectStoreError::CorruptedMetadata)?,
            retention_policy: RetentionPolicy::parse(&row.3)
                .map_err(ProjectStoreError::CorruptedMetadata)?,
            schema_version: row.4,
            created_at: row.5,
            updated_at: row.6,
        })
    }

    /// 重命名项目（不改变 `project_id`）。
    pub fn rename(&self, new_name: &str) -> Result<ProjectMeta, ProjectStoreError> {
        if new_name.trim().is_empty() {
            return Err(ProjectStoreError::CorruptedMetadata(
                "项目名称不能为空".to_string(),
            ));
        }
        let now = Utc::now().to_rfc3339();
        self.conn.execute(
            "UPDATE project_meta SET name = ?1, updated_at = ?2",
            params![new_name.trim(), now],
        )?;
        self.meta()
    }

    /// 写入一条历史运行索引记录（用于项目隔离与事务验证）。
    pub fn insert_run_summary(
        &self,
        run_id: &str,
        parent_run_id: Option<&str>,
        mode: ProjectMode,
        status: &str,
        outcome: &str,
    ) -> Result<RunSummaryRecord, ProjectStoreError> {
        let meta = self.meta()?;
        let now = Utc::now().to_rfc3339();
        self.conn.execute(
            "INSERT INTO runs (run_id, project_id, parent_run_id, mode, status, outcome, archived, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, ?7, ?8)",
            params![
                run_id,
                meta.project_id,
                parent_run_id,
                mode.as_str(),
                status,
                outcome,
                now,
                now
            ],
        )?;
        Ok(RunSummaryRecord {
            run_id: run_id.to_string(),
            project_id: meta.project_id,
            parent_run_id: parent_run_id.map(str::to_string),
            mode,
            profile_id: None,
            profile_revision: None,
            status: status.to_string(),
            outcome: outcome.to_string(),
            archived: false,
            created_at: now,
        })
    }

    /// 查询当前项目下的运行历史列表。
    pub fn list_runs(
        &self,
        include_archived: bool,
    ) -> Result<Vec<RunSummaryRecord>, ProjectStoreError> {
        let sql = if include_archived {
            "SELECT run_id, project_id, parent_run_id, mode, profile_id, profile_revision, status, outcome, archived, created_at
             FROM runs ORDER BY created_at ASC, run_id ASC"
        } else {
            "SELECT run_id, project_id, parent_run_id, mode, profile_id, profile_revision, status, outcome, archived, created_at
             FROM runs WHERE archived = 0 ORDER BY created_at ASC, run_id ASC"
        };
        let mut stmt = self.conn.prepare(sql)?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, Option<u32>>(5)?,
                r.get::<_, String>(6)?,
                r.get::<_, String>(7)?,
                r.get::<_, i64>(8)? != 0,
                r.get::<_, String>(9)?,
            ))
        })?;
        let mut out = Vec::new();
        for item in rows {
            let r = item?;
            out.push(RunSummaryRecord {
                run_id: r.0,
                project_id: r.1,
                parent_run_id: r.2,
                mode: ProjectMode::parse(&r.3).map_err(ProjectStoreError::CorruptedMetadata)?,
                profile_id: r.4,
                profile_revision: r.5,
                status: r.6,
                outcome: r.7,
                archived: r.8,
                created_at: r.9,
            });
        }
        Ok(out)
    }

    /// 执行带自动备份与事务回滚保护的 schema 迁移步骤。
    ///
    /// 失败时事务自动回滚、保留 `.bak` 备份文件，原库版本与旧记录保持完全可读。
    pub fn apply_migration(
        &mut self,
        step: &MigrationStep<'_>,
    ) -> Result<PathBuf, ProjectStoreError> {
        let current_version: u32 = self
            .conn
            .pragma_query_value(None, "user_version", |row| row.get(0))?;
        if current_version != step.from_version {
            return Err(ProjectStoreError::CorruptedMetadata(format!(
                "迁移前置版本不匹配：期望 v{}，实际 v{}",
                step.from_version, current_version
            )));
        }

        // 1. 迁移前强制执行完整物理备份（先刷出 WAL 确保单文件一致性）
        let _ = self.conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
        let backup_name = format!(
            "{}.bak.v{}.{}",
            PROJECT_DB_FILENAME,
            step.from_version,
            Uuid::new_v4().simple()
        );
        let backup_path = self.root.join(backup_name);
        fs::copy(&self.db_path, &backup_path)?;

        // 2. 在显式事务中应用迁移步骤
        let tx = self.conn.transaction()?;
        if let Err(reason) = (step.apply)(&tx) {
            drop(tx); // 自动回滚
            return Err(ProjectStoreError::MigrationFailed {
                backup_path,
                reason,
            });
        }

        let now = Utc::now().to_rfc3339();
        if let Err(err) = tx.execute(
            "UPDATE project_meta SET schema_version = ?1, updated_at = ?2",
            params![step.to_version, now],
        ) {
            drop(tx);
            return Err(ProjectStoreError::MigrationFailed {
                backup_path,
                reason: err.to_string(),
            });
        }
        if let Err(err) = tx.execute(
            "INSERT INTO schema_migrations (version, description, applied_at, backup_path)
             VALUES (?1, ?2, ?3, ?4)",
            params![
                step.to_version,
                step.description,
                now,
                backup_path.to_string_lossy().to_string()
            ],
        ) {
            drop(tx);
            return Err(ProjectStoreError::MigrationFailed {
                backup_path,
                reason: err.to_string(),
            });
        }
        if let Err(err) = tx.pragma_update(None, "user_version", step.to_version) {
            drop(tx);
            return Err(ProjectStoreError::MigrationFailed {
                backup_path,
                reason: err.to_string(),
            });
        }
        if let Err(err) = tx.commit() {
            return Err(ProjectStoreError::MigrationFailed {
                backup_path,
                reason: err.to_string(),
            });
        }

        // 同步更新项目标记文件版本
        let meta = self.meta()?;
        let marker = ProjectMarker {
            project_id: meta.project_id,
            schema_version: step.to_version,
            created_at: meta.created_at,
        };
        fs::write(
            self.root.join(PROJECT_MARKER_FILENAME),
            serde_json::to_vec_pretty(&marker)?,
        )?;

        Ok(backup_path)
    }
}

fn configure_connection(conn: &Connection) -> Result<(), rusqlite::Error> {
    conn.execute_batch(
        "PRAGMA foreign_keys = ON;
         PRAGMA journal_mode = WAL;
         PRAGMA busy_timeout = 3000;",
    )
}

fn init_v1_schema(tx: &rusqlite::Transaction<'_>) -> Result<(), rusqlite::Error> {
    tx.execute_batch(
        "CREATE TABLE project_meta (
            project_id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            mode TEXT NOT NULL,
            retention_policy TEXT NOT NULL,
            schema_version INTEGER NOT NULL,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );

        CREATE TABLE schema_migrations (
            version INTEGER PRIMARY KEY,
            description TEXT NOT NULL,
            applied_at TEXT NOT NULL,
            backup_path TEXT
        );

        CREATE TABLE profile_drafts (
            draft_id TEXT PRIMARY KEY,
            project_id TEXT NOT NULL,
            name TEXT NOT NULL,
            base_profile_id TEXT,
            base_revision INTEGER,
            config_json TEXT NOT NULL,
            edit_reason TEXT NOT NULL,
            updated_at TEXT NOT NULL,
            FOREIGN KEY(project_id) REFERENCES project_meta(project_id)
        );

        CREATE TABLE profile_revisions (
            profile_id TEXT NOT NULL,
            revision INTEGER NOT NULL,
            project_id TEXT NOT NULL,
            name TEXT NOT NULL,
            config_json TEXT NOT NULL,
            digest TEXT NOT NULL,
            edit_reason TEXT NOT NULL,
            created_at TEXT NOT NULL,
            PRIMARY KEY (profile_id, revision),
            FOREIGN KEY(project_id) REFERENCES project_meta(project_id)
        );

        CREATE TABLE inputs (
            input_id TEXT PRIMARY KEY,
            project_id TEXT NOT NULL,
            original_name TEXT NOT NULL,
            digest TEXT NOT NULL,
            size_bytes INTEGER NOT NULL,
            media_type TEXT NOT NULL,
            sheet_name TEXT,
            encoding TEXT,
            relative_path TEXT NOT NULL,
            available INTEGER NOT NULL DEFAULT 1,
            created_at TEXT NOT NULL,
            FOREIGN KEY(project_id) REFERENCES project_meta(project_id)
        );

        CREATE TABLE runs (
            run_id TEXT PRIMARY KEY,
            project_id TEXT NOT NULL,
            parent_run_id TEXT,
            mode TEXT NOT NULL,
            profile_id TEXT,
            profile_revision INTEGER,
            profile_digest TEXT,
            input_refs_json TEXT,
            seed_digest TEXT,
            baseline_label TEXT,
            candidate_label TEXT,
            status TEXT NOT NULL,
            outcome TEXT NOT NULL,
            archived INTEGER NOT NULL DEFAULT 0,
            owner_pid INTEGER,
            owner_token TEXT,
            heartbeat_at TEXT,
            manifest_path TEXT,
            started_at TEXT,
            ended_at TEXT,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL,
            FOREIGN KEY(project_id) REFERENCES project_meta(project_id)
        );

        CREATE INDEX idx_runs_project_created ON runs(project_id, created_at);
        CREATE INDEX idx_runs_parent ON runs(parent_run_id);

        CREATE TABLE project_lock (
            slot INTEGER PRIMARY KEY CHECK (slot = 1),
            owner_token TEXT NOT NULL,
            owner_pid INTEGER NOT NULL,
            run_id TEXT,
            acquired_at TEXT NOT NULL,
            heartbeat_at TEXT NOT NULL
        );",
    )
}
