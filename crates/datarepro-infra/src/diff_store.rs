//! 运行级差异持久化与游标分页查询（D2-06，覆盖 F08）。
//!
//! 关键设计：
//! - 独立运行级库 `diffs.sqlite`，避免大差异集阻塞 `project.sqlite`；
//! - 流式写入暂存表后按 `(kind_rank, key_token, field, left_ordinals, right_ordinals)` 稳定定序并赋运行内确定性 `diff_id`；
//! - 支持按类别、字段、键（规范 token 或解码键值）过滤，默认每页 100 条、最大 500 条；
//! - 游标绑定 `(run_id, filter_fingerprint)`，更改筛选条件绝不可沿用旧游标；
//! - 落盘前强校验两侧行数守恒，异常自动回滚。

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use chrono::Utc;
use datarepro_core::canonical::CompositeKey;
use datarepro_core::diff::{DiffItem, DiffKind, DiffSeverity, DiffSummary};
use datarepro_core::lifecycle::RunOutcome;
use datarepro_core::rules::CompiledContract;
use rusqlite::{params, types::Value, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::hash::sha256_hex;
use crate::snapshot_merge::{
    merge_snapshots_streaming, SnapshotMergeError, DEFAULT_STREAM_BATCH_ROWS,
};
use crate::snapshot_store::SnapshotStore;

/// 默认分页大小。
pub const DEFAULT_DIFF_PAGE_SIZE: usize = 100;
/// 最大允许分页大小。
pub const MAX_DIFF_PAGE_SIZE: usize = 500;

/// 差异持久化与查询错误。
#[derive(Debug, Error)]
pub enum DiffStoreError {
    #[error("分页大小 `{0}` 非法，允许范围为 1..=500")]
    InvalidPageSize(usize),
    #[error("游标格式非法: {0}")]
    InvalidCursor(String),
    #[error("游标与当前查询筛选条件或运行 ID 不匹配，不可沿用其他查询游标")]
    CursorFilterMismatch,
    #[error("未找到差异运行记录 `{0}`")]
    RunNotFound(String),
    #[error("行数守恒校验失败: {0}")]
    ConservationViolation(String),
    #[error("流式归并失败: {0}")]
    Merge(#[from] SnapshotMergeError),
    #[error("SQLite 错误: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("JSON 序列化/反序列化错误: {0}")]
    Json(#[from] serde_json::Error),
    #[error("I/O 错误: {0}")]
    Io(#[from] std::io::Error),
}

/// 差异筛选条件（所有维度均为可选与条件）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffQueryFilter {
    /// 按差异类别过滤（为空表示不限）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kinds: Option<Vec<DiffKind>>,
    /// 按规范字段名精确过滤。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    /// 按业务键（完整 key_token 或解码后的可读键文本）精确/子串过滤。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_query: Option<String>,
}

impl DiffQueryFilter {
    /// 计算与筛选语义一一对应的稳定指纹（对 kinds 排序去重，确保同义筛选指纹相同）。
    pub fn fingerprint(&self, run_id: &str) -> String {
        let mut norm_kinds: Vec<&'static str> = match &self.kinds {
            Some(ks) if !ks.is_empty() => {
                let set: BTreeSet<DiffKind> = ks.iter().copied().collect();
                set.into_iter().map(DiffKind::as_str).collect()
            }
            _ => Vec::new(),
        };
        norm_kinds.sort_unstable();
        let canonical = serde_json::json!({
            "run_id": run_id,
            "kinds": norm_kinds,
            "field": self.field.as_deref().unwrap_or(""),
            "key_query": self.key_query.as_deref().unwrap_or(""),
        });
        let bytes = serde_json::to_vec(&canonical).unwrap_or_default();
        sha256_hex(&bytes)[..24].to_string()
    }
}

/// 差异分页查询结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffPage {
    pub run_id: String,
    pub total_matched: u64,
    pub page_size: usize,
    pub items: Vec<DiffItem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    pub has_more: bool,
}

/// 已落盘的差异运行汇总元信息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredDiffRun {
    pub run_id: String,
    pub left_snapshot_id: String,
    pub right_snapshot_id: String,
    pub outcome: RunOutcome,
    pub summary: DiffSummary,
    pub total_diff_items: u64,
    pub created_at: String,
}

/// 运行级差异 SQLite 存储句柄。
pub struct DiffStore {
    db_path: PathBuf,
    conn: Connection,
}

impl DiffStore {
    pub fn open(db_path: impl AsRef<Path>) -> Result<Self, DiffStoreError> {
        let db_path = db_path.as_ref().to_path_buf();
        if let Some(parent) = db_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(&db_path)?;
        conn.execute_batch(
            "PRAGMA foreign_keys = ON;
             PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA temp_store = MEMORY;
             PRAGMA busy_timeout = 5000;",
        )?;
        init_diff_schema(&conn)?;
        Ok(Self { db_path, conn })
    }

    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    /// 流式执行双快照归并将全部差异与汇总原子落盘，校验两侧行数守恒。
    pub fn execute_and_persist_from_snapshots(
        &mut self,
        snapshot_store: &SnapshotStore,
        run_id: &str,
        left_snapshot_id: &str,
        right_snapshot_id: &str,
        compiled: &CompiledContract,
    ) -> Result<StoredDiffRun, DiffStoreError> {
        let tx = self.conn.transaction()?;

        // 清理可能残留的同名 run_id 暂存/历史数据（幂等重写）
        tx.execute(
            "DELETE FROM diff_items_staging WHERE run_id = ?1",
            params![run_id],
        )?;
        tx.execute("DELETE FROM diff_items WHERE run_id = ?1", params![run_id])?;
        tx.execute("DELETE FROM diff_runs WHERE run_id = ?1", params![run_id])?;

        let summary = {
            let mut insert_staging = tx.prepare_cached(
                "INSERT INTO diff_items_staging (
                    run_id, kind_rank, kind, severity, key_token, key_display, field,
                    left_ordinals_json, right_ordinals_json,
                    left_value, right_value, left_canonical_value, right_canonical_value,
                    matched_rule_id, detail
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            )?;

            let mut write_err: Option<DiffStoreError> = None;
            let merge_res = merge_snapshots_streaming(
                snapshot_store,
                left_snapshot_id,
                right_snapshot_id,
                compiled,
                DEFAULT_STREAM_BATCH_ROWS,
                |item| {
                    if write_err.is_some() {
                        return Ok(());
                    }
                    let key_display = decode_key_display(&item.key_token);
                    let sev_str = severity_to_str(item.severity);
                    let left_ords = match serde_json::to_string(&item.left_ordinals) {
                        Ok(s) => s,
                        Err(e) => {
                            write_err = Some(DiffStoreError::Json(e));
                            return Ok(());
                        }
                    };
                    let right_ords = match serde_json::to_string(&item.right_ordinals) {
                        Ok(s) => s,
                        Err(e) => {
                            write_err = Some(DiffStoreError::Json(e));
                            return Ok(());
                        }
                    };
                    if let Err(e) = insert_staging.execute(params![
                        run_id,
                        item.kind.sort_rank() as i64,
                        item.kind.as_str(),
                        sev_str,
                        item.key_token,
                        key_display,
                        item.field.as_deref().unwrap_or(""),
                        left_ords,
                        right_ords,
                        item.left_value,
                        item.right_value,
                        item.left_canonical_value,
                        item.right_canonical_value,
                        item.matched_rule_id,
                        item.detail,
                    ]) {
                        write_err = Some(DiffStoreError::Sqlite(e));
                    }
                    Ok(())
                },
            );

            if let Some(err) = write_err {
                return Err(err);
            }
            merge_res?
        };

        // 汇总前再次强校验双侧行数守恒
        summary
            .verify_row_conservation()
            .map_err(DiffStoreError::ConservationViolation)?;

        let outcome = summary.derive_outcome();
        let created_at = Utc::now().to_rfc3339();
        let summary_json = serde_json::to_string(&summary)?;

        // 先插入 diff_runs 满足外键约束
        let total_diff_items: i64 = tx.query_row(
            "SELECT COUNT(*) FROM diff_items_staging WHERE run_id = ?1",
            params![run_id],
            |r| r.get(0),
        )?;

        tx.execute(
            "INSERT INTO diff_runs (
                run_id, left_snapshot_id, right_snapshot_id, outcome,
                summary_json, total_diff_items, created_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                run_id,
                left_snapshot_id,
                right_snapshot_id,
                outcome_to_str(outcome),
                summary_json,
                total_diff_items,
                created_at,
            ],
        )?;

        // 按 (kind_rank, key_token, field, left_ordinals_json, right_ordinals_json) 稳定定序并写入最终 diff_items
        tx.execute(
            "INSERT INTO diff_items (
                run_id, seq, diff_id, kind_rank, kind, severity, key_token, key_display, field,
                left_ordinals_json, right_ordinals_json,
                left_value, right_value, left_canonical_value, right_canonical_value,
                matched_rule_id, detail
             )
             SELECT
                run_id,
                seq,
                printf('diff_%08d', seq),
                kind_rank, kind, severity, key_token, key_display, field,
                left_ordinals_json, right_ordinals_json,
                left_value, right_value, left_canonical_value, right_canonical_value,
                matched_rule_id, detail
             FROM (
                SELECT
                    run_id,
                    ROW_NUMBER() OVER (
                        ORDER BY kind_rank ASC, key_token ASC, field ASC,
                                 left_ordinals_json ASC, right_ordinals_json ASC
                    ) AS seq,
                    kind_rank, kind, severity, key_token, key_display, field,
                    left_ordinals_json, right_ordinals_json,
                    left_value, right_value, left_canonical_value, right_canonical_value,
                    matched_rule_id, detail
                FROM diff_items_staging
                WHERE run_id = ?1
             )",
            params![run_id],
        )?;

        tx.execute(
            "DELETE FROM diff_items_staging WHERE run_id = ?1",
            params![run_id],
        )?;
        tx.commit()?;

        Ok(StoredDiffRun {
            run_id: run_id.to_string(),
            left_snapshot_id: left_snapshot_id.to_string(),
            right_snapshot_id: right_snapshot_id.to_string(),
            outcome,
            summary,
            total_diff_items: total_diff_items as u64,
            created_at,
        })
    }

    /// 读取已持久化的差异运行汇总。
    pub fn get_diff_run(&self, run_id: &str) -> Result<Option<StoredDiffRun>, DiffStoreError> {
        let row = self
            .conn
            .query_row(
                "SELECT run_id, left_snapshot_id, right_snapshot_id, outcome,
                        summary_json, total_diff_items, created_at
                 FROM diff_runs WHERE run_id = ?1",
                params![run_id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, i64>(5)? as u64,
                        r.get::<_, String>(6)?,
                    ))
                },
            )
            .optional()?;

        let Some(r) = row else {
            return Ok(None);
        };
        let outcome = parse_outcome(&r.3)?;
        let summary: DiffSummary = serde_json::from_str(&r.4)?;
        Ok(Some(StoredDiffRun {
            run_id: r.0,
            left_snapshot_id: r.1,
            right_snapshot_id: r.2,
            outcome,
            summary,
            total_diff_items: r.5,
            created_at: r.6,
        }))
    }

    /// 按运行内稳定 ID 查询单条差异项。
    pub fn get_diff_item_by_id(
        &self,
        run_id: &str,
        diff_id: &str,
    ) -> Result<Option<DiffItem>, DiffStoreError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT diff_id, kind, severity, key_token, field,
                    left_ordinals_json, right_ordinals_json,
                    left_value, right_value, left_canonical_value, right_canonical_value,
                    matched_rule_id, detail
             FROM diff_items
             WHERE run_id = ?1 AND diff_id = ?2",
        )?;
        let mut rows = stmt.query(params![run_id, diff_id])?;
        if let Some(row) = rows.next()? {
            Ok(Some(row_to_diff_item(row)?))
        } else {
            Ok(None)
        }
    }

    /// 带类别/字段/键筛选与筛选绑定游标的分页查询。
    pub fn query_diffs(
        &self,
        run_id: &str,
        filter: &DiffQueryFilter,
        cursor: Option<&str>,
        page_size: Option<usize>,
    ) -> Result<DiffPage, DiffStoreError> {
        let size = page_size.unwrap_or(DEFAULT_DIFF_PAGE_SIZE);
        if size == 0 || size > MAX_DIFF_PAGE_SIZE {
            return Err(DiffStoreError::InvalidPageSize(size));
        }

        // 确认 run_id 存在
        let exists: Option<i64> = self
            .conn
            .query_row(
                "SELECT 1 FROM diff_runs WHERE run_id = ?1",
                params![run_id],
                |r| r.get(0),
            )
            .optional()?;
        if exists.is_none() {
            return Err(DiffStoreError::RunNotFound(run_id.to_string()));
        }

        let expected_fp = filter.fingerprint(run_id);
        let after_seq: i64 = match cursor {
            None => 0,
            Some(raw) => {
                let (fp, seq) = parse_cursor(raw)?;
                if fp != expected_fp {
                    return Err(DiffStoreError::CursorFilterMismatch);
                }
                seq
            }
        };

        let (where_clause, base_params) = build_filter_where(run_id, filter);

        // 先查总匹配条数（独立于游标位置）
        let count_sql = format!("SELECT COUNT(*) FROM diff_items WHERE {where_clause}");
        let total_matched: i64 = self.conn.query_row(
            &count_sql,
            rusqlite::params_from_iter(base_params.iter()),
            |r| r.get(0),
        )?;

        // 拉取 page_size + 1 条判断 has_more
        let mut page_params = base_params;
        page_params.push(Value::Integer(after_seq));
        page_params.push(Value::Integer((size + 1) as i64));

        let seq_idx = page_params.len() - 1;
        let lim_idx = page_params.len();
        let page_sql = format!(
            "SELECT seq, diff_id, kind, severity, key_token, field,
                    left_ordinals_json, right_ordinals_json,
                    left_value, right_value, left_canonical_value, right_canonical_value,
                    matched_rule_id, detail
             FROM diff_items
             WHERE {where_clause} AND seq > ?{seq_idx}
             ORDER BY seq ASC
             LIMIT ?{lim_idx}"
        );

        let mut stmt = self.conn.prepare(&page_sql)?;
        let mut rows = stmt.query(rusqlite::params_from_iter(page_params.iter()))?;

        let mut items = Vec::with_capacity(size);
        let mut last_seq = after_seq;
        let mut has_more = false;

        while let Some(row) = rows.next()? {
            if items.len() == size {
                has_more = true;
                break;
            }
            last_seq = row.get::<_, i64>(0)?;
            items.push(row_to_diff_item_offset(row, 1)?);
        }

        let next_cursor = if has_more {
            Some(encode_cursor(&expected_fp, last_seq))
        } else {
            None
        };

        Ok(DiffPage {
            run_id: run_id.to_string(),
            total_matched: total_matched as u64,
            page_size: size,
            items,
            next_cursor,
            has_more,
        })
    }

    /// 按稳定序号读取一次运行的全部差异项，供目标冻结与合取判定使用。
    pub fn list_all_diff_items(&self, run_id: &str) -> Result<Vec<DiffItem>, DiffStoreError> {
        let exists: Option<i64> = self
            .conn
            .query_row(
                "SELECT 1 FROM diff_runs WHERE run_id = ?1",
                params![run_id],
                |r| r.get(0),
            )
            .optional()?;
        if exists.is_none() {
            return Err(DiffStoreError::RunNotFound(run_id.to_string()));
        }
        let mut stmt = self.conn.prepare(
            "SELECT diff_id, kind, severity, key_token, field,
                    left_ordinals_json, right_ordinals_json,
                    left_value, right_value, left_canonical_value, right_canonical_value,
                    matched_rule_id, detail
             FROM diff_items
             WHERE run_id = ?1
             ORDER BY seq ASC",
        )?;
        let mut rows = stmt.query(params![run_id])?;
        let mut items = Vec::new();
        while let Some(row) = rows.next()? {
            items.push(row_to_diff_item(row)?);
        }
        Ok(items)
    }
}

fn encode_cursor(filter_fp: &str, last_seq: i64) -> String {
    format!("v1:{filter_fp}:{last_seq}")
}

fn parse_cursor(raw: &str) -> Result<(String, i64), DiffStoreError> {
    let mut parts = raw.split(':');
    let ver = parts
        .next()
        .ok_or_else(|| DiffStoreError::InvalidCursor("缺少版本前缀".into()))?;
    if ver != "v1" {
        return Err(DiffStoreError::InvalidCursor(format!(
            "不支持的游标版本 `{ver}`"
        )));
    }
    let fp = parts
        .next()
        .ok_or_else(|| DiffStoreError::InvalidCursor("缺少筛选指纹".into()))?;
    let seq_str = parts
        .next()
        .ok_or_else(|| DiffStoreError::InvalidCursor("缺少位置序号".into()))?;
    if parts.next().is_some() || fp.is_empty() {
        return Err(DiffStoreError::InvalidCursor("游标段数非法".into()));
    }
    let seq: i64 = seq_str
        .parse()
        .map_err(|_| DiffStoreError::InvalidCursor(format!("非法序号 `{seq_str}`")))?;
    if seq < 0 {
        return Err(DiffStoreError::InvalidCursor("序号不可为负".into()));
    }
    Ok((fp.to_string(), seq))
}

fn build_filter_where(run_id: &str, filter: &DiffQueryFilter) -> (String, Vec<Value>) {
    let mut clauses = vec!["run_id = ?1".to_string()];
    let mut values = vec![Value::Text(run_id.to_string())];

    if let Some(kinds) = &filter.kinds {
        if !kinds.is_empty() {
            let unique: BTreeSet<DiffKind> = kinds.iter().copied().collect();
            let mut placeholders = Vec::with_capacity(unique.len());
            for k in unique {
                values.push(Value::Text(k.as_str().to_string()));
                placeholders.push(format!("?{}", values.len()));
            }
            clauses.push(format!("kind IN ({})", placeholders.join(", ")));
        }
    }

    if let Some(field) = &filter.field {
        if !field.is_empty() {
            values.push(Value::Text(field.clone()));
            clauses.push(format!("field = ?{}", values.len()));
        }
    }

    if let Some(key_q) = &filter.key_query {
        if !key_q.is_empty() {
            let like_pat = format!("%{}%", escape_like(key_q));
            values.push(Value::Text(key_q.clone()));
            let exact_idx = values.len();
            values.push(Value::Text(like_pat));
            let like_idx = values.len();
            clauses.push(format!(
                "(key_token = ?{exact_idx} OR key_display = ?{exact_idx} OR key_display LIKE ?{like_idx} ESCAPE '\\')"
            ));
        }
    }

    (clauses.join(" AND "), values)
}

fn escape_like(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

fn decode_key_display(key_token: &str) -> String {
    match CompositeKey::decode_component_values(key_token) {
        Some(parts) => parts.join("|"),
        None => key_token.to_string(),
    }
}

fn row_to_diff_item(row: &rusqlite::Row<'_>) -> Result<DiffItem, DiffStoreError> {
    row_to_diff_item_offset(row, 0)
}

fn row_to_diff_item_offset(
    row: &rusqlite::Row<'_>,
    offset: usize,
) -> Result<DiffItem, DiffStoreError> {
    let diff_id: String = row.get(offset)?;
    let kind_str: String = row.get(offset + 1)?;
    let sev_str: String = row.get(offset + 2)?;
    let key_token: String = row.get(offset + 3)?;
    let field_raw: String = row.get(offset + 4)?;
    let left_ords_json: String = row.get(offset + 5)?;
    let right_ords_json: String = row.get(offset + 6)?;
    let left_value: Option<String> = row.get(offset + 7)?;
    let right_value: Option<String> = row.get(offset + 8)?;
    let left_canonical_value: Option<String> = row.get(offset + 9)?;
    let right_canonical_value: Option<String> = row.get(offset + 10)?;
    let matched_rule_id: Option<String> = row.get(offset + 11)?;
    let detail: String = row.get(offset + 12)?;

    let kind = DiffKind::parse(&kind_str)
        .map_err(|e| DiffStoreError::ConservationViolation(format!("损坏的差异类别: {e}")))?;
    let severity = parse_severity(&sev_str)?;
    let left_ordinals: Vec<u64> = serde_json::from_str(&left_ords_json)?;
    let right_ordinals: Vec<u64> = serde_json::from_str(&right_ords_json)?;

    Ok(DiffItem {
        diff_id,
        kind,
        severity,
        key_token,
        field: if field_raw.is_empty() {
            None
        } else {
            Some(field_raw)
        },
        left_ordinals,
        right_ordinals,
        left_value,
        right_value,
        left_canonical_value,
        right_canonical_value,
        matched_rule_id,
        detail,
    })
}

fn severity_to_str(s: DiffSeverity) -> &'static str {
    match s {
        DiffSeverity::Inconclusive => "inconclusive",
        DiffSeverity::Unapproved => "unapproved",
        DiffSeverity::Allowed => "allowed",
    }
}

fn parse_severity(s: &str) -> Result<DiffSeverity, DiffStoreError> {
    match s {
        "inconclusive" => Ok(DiffSeverity::Inconclusive),
        "unapproved" => Ok(DiffSeverity::Unapproved),
        "allowed" => Ok(DiffSeverity::Allowed),
        other => Err(DiffStoreError::ConservationViolation(format!(
            "未知严重等级 `{other}`"
        ))),
    }
}

fn outcome_to_str(o: RunOutcome) -> &'static str {
    match o {
        RunOutcome::NotExecuted => "not_executed",
        RunOutcome::Identical => "identical",
        RunOutcome::AllowedChangesOnly => "allowed_changes_only",
        RunOutcome::UnapprovedDifferences => "unapproved_differences",
        RunOutcome::Inconclusive => "inconclusive",
        RunOutcome::Error => "error",
    }
}

fn parse_outcome(s: &str) -> Result<RunOutcome, DiffStoreError> {
    match s {
        "not_executed" => Ok(RunOutcome::NotExecuted),
        "identical" => Ok(RunOutcome::Identical),
        "allowed_changes_only" => Ok(RunOutcome::AllowedChangesOnly),
        "unapproved_differences" => Ok(RunOutcome::UnapprovedDifferences),
        "inconclusive" => Ok(RunOutcome::Inconclusive),
        "error" => Ok(RunOutcome::Error),
        other => Err(DiffStoreError::ConservationViolation(format!(
            "未知运行结论 `{other}`"
        ))),
    }
}

fn init_diff_schema(conn: &Connection) -> Result<(), rusqlite::Error> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS diff_runs (
            run_id TEXT PRIMARY KEY,
            left_snapshot_id TEXT NOT NULL,
            right_snapshot_id TEXT NOT NULL,
            outcome TEXT NOT NULL,
            summary_json TEXT NOT NULL,
            total_diff_items INTEGER NOT NULL,
            created_at TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS diff_items_staging (
            run_id TEXT NOT NULL,
            kind_rank INTEGER NOT NULL,
            kind TEXT NOT NULL,
            severity TEXT NOT NULL,
            key_token TEXT NOT NULL,
            key_display TEXT NOT NULL,
            field TEXT NOT NULL,
            left_ordinals_json TEXT NOT NULL,
            right_ordinals_json TEXT NOT NULL,
            left_value TEXT,
            right_value TEXT,
            left_canonical_value TEXT,
            right_canonical_value TEXT,
            matched_rule_id TEXT,
            detail TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS diff_items (
            run_id TEXT NOT NULL,
            seq INTEGER NOT NULL,
            diff_id TEXT NOT NULL,
            kind_rank INTEGER NOT NULL,
            kind TEXT NOT NULL,
            severity TEXT NOT NULL,
            key_token TEXT NOT NULL,
            key_display TEXT NOT NULL,
            field TEXT NOT NULL,
            left_ordinals_json TEXT NOT NULL,
            right_ordinals_json TEXT NOT NULL,
            left_value TEXT,
            right_value TEXT,
            left_canonical_value TEXT,
            right_canonical_value TEXT,
            matched_rule_id TEXT,
            detail TEXT NOT NULL,
            PRIMARY KEY (run_id, seq),
            UNIQUE (run_id, diff_id),
            FOREIGN KEY(run_id) REFERENCES diff_runs(run_id)
        );

        CREATE INDEX IF NOT EXISTS idx_diff_items_kind
            ON diff_items(run_id, kind, seq);

        CREATE INDEX IF NOT EXISTS idx_diff_items_field
            ON diff_items(run_id, field, seq);

        CREATE INDEX IF NOT EXISTS idx_diff_items_key
            ON diff_items(run_id, key_display, seq);",
    )
}
