//! 项目运行历史索引、制品存在性校验与清理预览/保护（D2-10，覆盖 F01、F15-T03）。

use std::fs;
use std::path::{Path, PathBuf};

use chrono::Utc;
use datarepro_core::lifecycle::{RunOutcome, RunStatus};
use rusqlite::{params, types::Value};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::compare_service::CompareManifest;
use crate::project_store::{ProjectStore, ProjectStoreError};

/// 历史查询筛选条件。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryQueryFilter {
    /// 起始时间（含，RFC3339 字符串）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_after: Option<String>,
    /// 截止时间（含，RFC3339 字符串）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_before: Option<String>,
    /// 按基线或待测版本标签筛选（精确或包含匹配）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version_label: Option<String>,
    /// 按独立业务结论筛选。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<RunOutcome>,
    /// 是否包含已归档运行（默认 false）。
    #[serde(default)]
    pub include_archived: bool,
}

/// 单个关联制品的存在性检查结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactPresence {
    pub artifact_id: String,
    pub artifact_type: String,
    pub relative_path: String,
    pub declared_size_bytes: u64,
    pub exists: bool,
}

/// 历史运行摘要条目（即使部分附件丢失，仍可展示历史摘要并明确标缺失）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunHistoryEntry {
    pub run_id: String,
    pub mode: String,
    pub profile_id: String,
    pub profile_revision: u32,
    pub baseline_label: String,
    pub candidate_label: String,
    pub status: String,
    pub outcome: String,
    pub archived: bool,
    pub created_at: String,
    pub disk_usage_bytes: u64,
    pub artifacts: Vec<ArtifactPresence>,
    pub missing_artifacts: Vec<String>,
    pub missing_inputs: Vec<String>,
    pub referenced_case_ids: Vec<String>,
    pub can_replay: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replay_unavailable_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_diff_items: Option<u64>,
}

/// 清理操作类型（严格区分归档、清临时文件与清理重型制品）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum CleanupAction {
    /// 归档指定运行（仅隐藏，绝不删除任何物理文件）。
    ArchiveRun { run_id: String },
    /// 仅移除工作区中的 `.tmp` 临时半成品文件。
    RemoveTempFiles,
    /// 清理指定运行的重型数据制品（保留清单摘要与元数据；若为案例唯一副本则禁止移除）。
    PurgeRunArtifacts { run_id: String },
}

/// 清理预览结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CleanupPreview {
    pub action: CleanupAction,
    pub deletes_files: bool,
    pub affected_paths: Vec<String>,
    pub reclaimable_bytes: u64,
    pub referenced_case_ids: Vec<String>,
    pub blocked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub block_reason: Option<String>,
}

/// 清理执行结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CleanupExecutionResult {
    pub action: CleanupAction,
    pub removed_paths: Vec<String>,
    pub reclaimed_bytes: u64,
}

/// 历史与清理错误。
#[derive(Debug, Error)]
pub enum HistoryError {
    #[error("历史时间不是有效的 RFC3339 时间: {0}")]
    InvalidTime(#[from] chrono::ParseError),
    #[error("清理被拒绝：运行 `{run_id}` 关联了回归案例（{case_ids:?}）的唯一副本，不可直接移除")]
    ProtectedByCaseReference {
        run_id: String,
        case_ids: Vec<String>,
    },
    #[error("运行尚未结束或目录不安全，无法清理: {0}")]
    UnsafeRun(String),
    #[error("未找到运行 `{0}`")]
    RunNotFound(String),
    #[error("项目存储错误: {0}")]
    Project(#[from] ProjectStoreError),
    #[error("SQLite 错误: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("I/O 错误: {0}")]
    Io(#[from] std::io::Error),
}

/// 幂等初始化案例引用表（用于保护关联案例的唯一副本不被直接清理）。
pub fn ensure_case_refs_table(project: &ProjectStore) -> Result<(), HistoryError> {
    project.connection().execute_batch(
        "CREATE TABLE IF NOT EXISTS case_artifact_refs (
            case_id TEXT NOT NULL,
            run_id TEXT NOT NULL,
            artifact_path TEXT NOT NULL,
            is_sole_copy INTEGER NOT NULL DEFAULT 1,
            created_at TEXT NOT NULL,
            PRIMARY KEY (case_id, run_id, artifact_path)
        );
        CREATE INDEX IF NOT EXISTS idx_case_refs_run ON case_artifact_refs(run_id);",
    )?;
    Ok(())
}

/// 登记一条案例对运行制品的引用（供 D5 案例固化及清理保护复用）。
pub fn register_case_artifact_ref(
    project: &ProjectStore,
    case_id: &str,
    run_id: &str,
    artifact_path: &str,
    is_sole_copy: bool,
) -> Result<(), HistoryError> {
    ensure_case_refs_table(project)?;
    let now = Utc::now().to_rfc3339();
    project.connection().execute(
        "INSERT OR REPLACE INTO case_artifact_refs (case_id, run_id, artifact_path, is_sole_copy, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![case_id, run_id, artifact_path, if is_sole_copy { 1 } else { 0 }, now],
    )?;
    Ok(())
}

/// 按时间、版本及结论筛选项目历史运行，并逐项检查物理制品与输入副本存在性（覆盖 F15-T03）。
pub fn query_run_history(
    project: &ProjectStore,
    filter: &HistoryQueryFilter,
) -> Result<Vec<RunHistoryEntry>, HistoryError> {
    let mut art_stmt = if has_table(project, "artifacts")? {
        Some(project.connection().prepare(
            "SELECT artifact_id, artifact_type, relative_path, size_bytes
             FROM artifacts WHERE run_id = ?1
               AND artifact_type NOT IN ('external_report_json', 'external_report_html')
             ORDER BY created_at ASC",
        )?)
    } else {
        None
    };

    let mut clauses = Vec::new();
    let mut values: Vec<Value> = Vec::new();

    if !filter.include_archived {
        clauses.push("archived = 0".to_string());
    }
    let parse = chrono::DateTime::parse_from_rfc3339;
    let after = filter.created_after.as_deref().map(parse).transpose()?;
    let before = filter.created_before.as_deref().map(parse).transpose()?;
    if let Some(ref ver) = filter.version_label {
        values.push(Value::Text(ver.clone()));
        let idx = values.len();
        clauses.push(format!(
            "(instr(baseline_label, ?{idx}) OR instr(candidate_label, ?{idx}))"
        ));
    }
    if let Some(outcome) = filter.outcome {
        values.push(Value::Text(outcome.as_str().to_string()));
        clauses.push(format!("outcome = ?{}", values.len()));
    }

    let where_sql = if clauses.is_empty() {
        "1 = 1".to_string()
    } else {
        clauses.join(" AND ")
    };

    let sql = format!(
        "SELECT run_id, mode, COALESCE(profile_id, ''), COALESCE(profile_revision, 0),
                COALESCE(baseline_label, ''), COALESCE(candidate_label, ''),
                status, outcome, archived, created_at, COALESCE(input_refs_json, '[]')
         FROM runs
         WHERE {where_sql}
         ORDER BY run_id DESC"
    );

    let mut stmt = project.connection().prepare(&sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(values.iter()), |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, u32>(3)?,
            r.get::<_, String>(4)?,
            r.get::<_, String>(5)?,
            r.get::<_, String>(6)?,
            r.get::<_, String>(7)?,
            r.get::<_, i64>(8)? != 0,
            r.get::<_, String>(9)?,
            r.get::<_, String>(10)?,
        ))
    })?;

    let mut out = Vec::new();
    for item in rows {
        let r = item?;
        let created = parse(&r.9)?;
        if after.is_some_and(|v| created < v) || before.is_some_and(|v| created > v) {
            continue;
        }
        let run_id = r.0;
        let mode = r.1;
        let input_ids: Vec<String> = serde_json::from_str(&r.10).unwrap_or_default();

        // 检查关联输入文件是否存在
        let mut missing_inputs = Vec::new();
        for iid in &input_ids {
            match project.get_input(iid) {
                Ok(inp) => {
                    let abs = project.root().join(&inp.relative_path);
                    if !inp.available || !abs.is_file() {
                        missing_inputs.push(inp.relative_path);
                    }
                }
                Err(_) => missing_inputs.push(format!("input:{iid}")),
            }
        }

        // 检查 artifacts 登记的所有制品存在性
        let mut artifacts = Vec::new();
        let mut missing_artifacts = Vec::new();
        if let Some(ref mut art_stmt) = art_stmt {
            let art_rows = art_stmt.query_map(params![&run_id], |ar| {
                Ok((
                    ar.get::<_, String>(0)?,
                    ar.get::<_, String>(1)?,
                    ar.get::<_, String>(2)?,
                    ar.get::<_, i64>(3)? as u64,
                ))
            })?;

            for ar in art_rows {
                let (art_id, art_type, rel_path, size_bytes) = ar?;
                let abs = project.root().join(&rel_path);
                let exists = abs.is_file();
                if !exists {
                    missing_artifacts.push(rel_path.clone());
                }
                artifacts.push(ArtifactPresence {
                    artifact_id: art_id,
                    artifact_type: art_type,
                    relative_path: rel_path,
                    declared_size_bytes: size_bytes,
                    exists,
                });
            }
        }
        // 同时检查运行目录下 compare_manifest.json 声明的运行级数据库是否存在
        let run_dir = project.root().join("runs").join(&run_id);
        let manifest_path = run_dir.join("compare_manifest.json");
        let mut total_diff_items = None;
        if manifest_path.exists() {
            if let Ok(raw) = fs::read_to_string(&manifest_path) {
                if let Ok(m) = serde_json::from_str::<CompareManifest>(&raw) {
                    total_diff_items = Some(m.total_diff_items);
                    for rel in [&m.snapshots_db_relative_path, &m.diffs_db_relative_path]
                        .into_iter()
                        .flatten()
                    {
                        if !project.root().join(rel).is_file() && !missing_artifacts.contains(rel) {
                            missing_artifacts.push(rel.clone());
                        }
                    }
                }
            }
        } else {
            let rel_m = format!("runs/{run_id}/compare_manifest.json");
            if !missing_artifacts.contains(&rel_m) {
                missing_artifacts.push(rel_m);
            }
        }

        let disk_usage_bytes = dir_disk_usage(&run_dir);
        let referenced_case_ids = list_referenced_cases(project, &run_id)?;

        // 诚实判断可否重放：只要离线模式或存在缺失输入/缺失制品，绝不冒充可以复现
        let (can_replay, replay_unavailable_reason) = if !missing_artifacts.is_empty()
            || !missing_inputs.is_empty()
        {
            (
                false,
                Some(format!(
                    "存在缺失制品或附件（缺失制品 {} 项，缺失输入 {} 项），仅可查看历史摘要，不可复现",
                    missing_artifacts.len(),
                    missing_inputs.len()
                )),
            )
        } else if mode == "snapshot_only" {
            (
                false,
                Some("离线双快照模式缺少可重放导入器，仅可回溯摘要与差异".to_string()),
            )
        } else {
            (true, None)
        };

        out.push((
            created,
            RunHistoryEntry {
                run_id,
                mode,
                profile_id: r.2,
                profile_revision: r.3,
                baseline_label: r.4,
                candidate_label: r.5,
                status: r.6,
                outcome: r.7,
                archived: r.8,
                created_at: r.9,
                disk_usage_bytes,
                artifacts,
                missing_artifacts,
                missing_inputs,
                referenced_case_ids,
                can_replay,
                replay_unavailable_reason,
                total_diff_items,
            },
        ));
    }

    out.sort_by_key(|(created, _)| std::cmp::Reverse(*created));
    Ok(out.into_iter().map(|(_, entry)| entry).collect())
}

/// 预览清理操作的影响范围、释放空间与案例引用保护状态（纯只读，不改动任何文件）。
pub fn preview_cleanup(
    project: &ProjectStore,
    action: &CleanupAction,
) -> Result<CleanupPreview, HistoryError> {
    match action {
        CleanupAction::ArchiveRun { run_id } => {
            let _ = project
                .get_frozen_run(run_id)
                .map_err(|_| HistoryError::RunNotFound(run_id.clone()))?;
            let refs = list_referenced_cases(project, run_id)?;
            Ok(CleanupPreview {
                action: action.clone(),
                deletes_files: false,
                affected_paths: vec![],
                reclaimable_bytes: 0,
                referenced_case_ids: refs,
                blocked: false,
                block_reason: None,
            })
        }
        CleanupAction::RemoveTempFiles => {
            let tmp_files = collect_temp_files(project)?;
            let mut reclaimable = 0u64;
            let mut affected = Vec::new();
            for p in tmp_files {
                reclaimable += fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
                affected.push(relative_str(project.root(), &p));
            }
            Ok(CleanupPreview {
                action: action.clone(),
                deletes_files: !affected.is_empty(),
                affected_paths: affected,
                reclaimable_bytes: reclaimable,
                referenced_case_ids: vec![],
                blocked: false,
                block_reason: None,
            })
        }
        CleanupAction::PurgeRunArtifacts { run_id } => {
            let run = project.get_frozen_run(run_id)?;
            if !terminal(&run.status) || !safe_run_dir(project.root(), run_id) {
                return Err(HistoryError::UnsafeRun(run_id.clone()));
            }
            let sole_cases = list_sole_copy_cases(project, run_id)?;
            let all_cases = list_referenced_cases(project, run_id)?;
            let candidates = collect_purgeable_run_files(project.root(), run_id);

            let mut reclaimable = 0u64;
            let mut affected = Vec::new();
            for p in candidates {
                reclaimable += fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
                affected.push(relative_str(project.root(), &p));
            }

            let blocked = !sole_cases.is_empty();
            let block_reason = if blocked {
                Some(format!(
                    "运行 `{run_id}` 关联回归案例 {:?} 的唯一副本，禁止直接移除制品",
                    sole_cases
                ))
            } else {
                None
            };

            Ok(CleanupPreview {
                action: action.clone(),
                deletes_files: !blocked && !affected.is_empty(),
                affected_paths: affected,
                reclaimable_bytes: reclaimable,
                referenced_case_ids: all_cases,
                blocked,
                block_reason,
            })
        }
    }
}

/// 执行清理操作：归档绝不删文件；临时清理只删 `.tmp`；制品清理遇案例唯一副本强拒绝。
pub fn execute_cleanup(
    project: &ProjectStore,
    action: &CleanupAction,
) -> Result<CleanupExecutionResult, HistoryError> {
    // 在重新预览与移除之间阻止另一连接更改案例引用。
    let tx = rusqlite::Transaction::new_unchecked(
        project.connection(),
        rusqlite::TransactionBehavior::Immediate,
    )?;
    let preview = preview_cleanup(project, action)?;
    if preview.blocked {
        if let CleanupAction::PurgeRunArtifacts { run_id } = action {
            let sole = list_sole_copy_cases(project, run_id)?;
            return Err(HistoryError::ProtectedByCaseReference {
                run_id: run_id.clone(),
                case_ids: sole,
            });
        }
    }

    let mut result = CleanupExecutionResult {
        action: action.clone(),
        removed_paths: Vec::new(),
        reclaimed_bytes: 0,
    };
    if let CleanupAction::ArchiveRun { run_id } = action {
        project.archive_run(run_id)?;
    } else {
        for rel in preview.affected_paths {
            let path = project.root().join(&rel);
            let metadata = path.symlink_metadata()?;
            if metadata.is_file() {
                fs::remove_file(&path)?;
                result.reclaimed_bytes += metadata.len();
                result.removed_paths.push(rel);
            }
        }
    }
    tx.commit()?;
    Ok(result)
}

fn has_table(project: &ProjectStore, name: &str) -> Result<bool, HistoryError> {
    Ok(project.connection().query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
        [name],
        |r| r.get(0),
    )?)
}

fn list_referenced_cases(
    project: &ProjectStore,
    run_id: &str,
) -> Result<Vec<String>, HistoryError> {
    if !has_table(project, "case_artifact_refs")? {
        return Ok(Vec::new());
    }
    let mut stmt = project.connection().prepare(
        "SELECT DISTINCT case_id FROM case_artifact_refs WHERE run_id = ?1 ORDER BY case_id ASC",
    )?;
    let rows = stmt.query_map(params![run_id], |r| r.get::<_, String>(0))?;
    let mut out = Vec::new();
    for item in rows {
        out.push(item?);
    }
    Ok(out)
}

fn list_sole_copy_cases(project: &ProjectStore, run_id: &str) -> Result<Vec<String>, HistoryError> {
    if !has_table(project, "case_artifact_refs")? {
        return Ok(Vec::new());
    }
    let mut stmt = project.connection().prepare(
        "SELECT DISTINCT case_id FROM case_artifact_refs
         WHERE run_id = ?1 AND is_sole_copy = 1
         ORDER BY case_id ASC",
    )?;
    let rows = stmt.query_map(params![run_id], |r| r.get::<_, String>(0))?;
    let mut out = Vec::new();
    for item in rows {
        out.push(item?);
    }
    Ok(out)
}

fn collect_purgeable_run_files(project_root: &Path, run_id: &str) -> Vec<PathBuf> {
    let run_dir = project_root.join("runs").join(run_id);
    let mut files = Vec::new();
    for name in [
        "snapshots.sqlite",
        "snapshots.sqlite-wal",
        "snapshots.sqlite-shm",
        "diffs.sqlite",
        "diffs.sqlite-wal",
        "diffs.sqlite-shm",
    ] {
        let p = run_dir.join(name);
        if p.symlink_metadata().is_ok_and(|m| m.is_file()) {
            files.push(p);
        }
    }
    files
}

fn terminal(status: &str) -> bool {
    RunStatus::parse(status).is_ok_and(|s| s.is_terminal())
}

fn safe_run_dir(root: &Path, id: &str) -> bool {
    let runs = root.join("runs");
    !id.is_empty()
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        && [runs.clone(), runs.join(id)].iter().all(|p| {
            p.symlink_metadata()
                .is_ok_and(|m| m.is_dir() && !m.is_symlink())
        })
}

fn collect_temp_files(project: &ProjectStore) -> Result<Vec<PathBuf>, HistoryError> {
    let mut stmt = project
        .connection()
        .prepare("SELECT run_id,status FROM runs ORDER BY run_id")?;
    let mut rows = stmt.query([])?;
    let mut files = Vec::new();
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        if !terminal(&row.get::<_, String>(1)?)
            || !safe_run_dir(project.root(), &id)
            || !list_sole_copy_cases(project, &id)?.is_empty()
        {
            continue;
        }
        for name in [
            "compare_manifest.json.tmp",
            "snapshot_left_manifest.json.tmp",
            "snapshot_right_manifest.json.tmp",
        ] {
            let path = project.root().join("runs").join(&id).join(name);
            if path.symlink_metadata().is_ok_and(|m| m.is_file()) {
                files.push(path);
            }
        }
    }
    Ok(files)
}

fn dir_disk_usage(dir: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut total = 0u64;
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_symlink() {
            continue;
        } else if p.is_dir() {
            total += dir_disk_usage(&p);
        } else if let Ok(m) = fs::metadata(&p) {
            total += m.len();
        }
    }
    total
}

fn relative_str(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}
