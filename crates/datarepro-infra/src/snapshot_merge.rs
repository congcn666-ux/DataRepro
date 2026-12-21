//! 基于 SQLite 索引的流式双快照归并（D2-04，覆盖 F08-T02）。
//!
//! 关键约束：
//! - 依赖 `idx_snapshot_records_key(snapshot_id, key_valid, key_token, ordinal)` 索引顺序读取；
//! - 使用 keyset 分页（默认每批 1024 行）按 `(key_token, ordinal)` 流式消费，绝不把整表载入内存；
//! - 同一实现统一处理同序与乱序快照；
//! - 跨批次边界的重复键会自动拉取并聚合为完整 `KeyGroup`，防止重复组被截断。

use std::collections::VecDeque;

use datarepro_core::diff::{
    merge_sorted_key_groups, DiffItem, DiffSummary, InvalidKeyRecord, KeyGroup, MergeRecord,
};
use datarepro_core::rules::CompiledContract;
use rusqlite::{params, Connection};
use thiserror::Error;

use crate::snapshot_store::{SnapshotIngestError, SnapshotState, SnapshotStore};

/// 默认每次从 SQLite 索引流式拉取的行批大小。
pub const DEFAULT_STREAM_BATCH_ROWS: usize = 1024;

/// 流式快照归并错误。
#[derive(Debug, Error)]
pub enum SnapshotMergeError {
    #[error("快照不存在: {0}")]
    SnapshotNotFound(String),
    #[error("快照 `{snapshot_id}` 状态为 `{state}`，不可用于比较")]
    SnapshotNotReady { snapshot_id: String, state: String },
    #[error("行数守恒校验失败: {0}")]
    ConservationViolation(String),
    #[error("快照存储读取失败: {0}")]
    Store(#[from] SnapshotIngestError),
    #[error("SQLite 查询失败: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("记录反序列化失败: {0}")]
    Json(#[from] serde_json::Error),
}

/// 基于 `idx_snapshot_records_key` 索引的键集分页流式 `KeyGroup` 迭代器。
pub struct SqliteKeyGroupStream<'a> {
    conn: &'a Connection,
    snapshot_id: String,
    batch_size: usize,
    cursor: Option<(String, u64)>,
    exhausted: bool,
    buffer: VecDeque<MergeRecord>,
    batches_fetched: u64,
}

impl<'a> SqliteKeyGroupStream<'a> {
    pub fn new(conn: &'a Connection, snapshot_id: impl Into<String>, batch_size: usize) -> Self {
        Self {
            conn,
            snapshot_id: snapshot_id.into(),
            batch_size: batch_size.max(1),
            cursor: None,
            exhausted: false,
            buffer: VecDeque::new(),
            batches_fetched: 0,
        }
    }

    pub fn batches_fetched(&self) -> u64 {
        self.batches_fetched
    }

    fn fetch_next_batch(&mut self) -> Result<(), SnapshotMergeError> {
        if self.exhausted {
            return Ok(());
        }

        let limit = self.batch_size as i64;
        let prev_cursor = self.cursor.clone();
        let mut fetched = 0usize;

        let mut push_row = |ordinal: u64,
                            key_token: String,
                            canonical_json: String,
                            raw_json: String|
         -> Result<(), SnapshotMergeError> {
            let canonical_fields = serde_json::from_str(&canonical_json)?;
            let raw_fields = serde_json::from_str(&raw_json)?;
            self.cursor = Some((key_token.clone(), ordinal));
            self.buffer.push_back(MergeRecord {
                ordinal,
                key_token,
                canonical_fields,
                raw_fields,
            });
            fetched += 1;
            Ok(())
        };

        match prev_cursor {
            None => {
                let mut stmt = self.conn.prepare_cached(
                    "SELECT ordinal, key_token, canonical_json, raw_json
                     FROM snapshot_records
                     WHERE snapshot_id = ?1 AND key_valid = 1
                     ORDER BY key_token ASC, ordinal ASC
                     LIMIT ?2",
                )?;
                let mut rows = stmt.query(params![&self.snapshot_id, limit])?;
                while let Some(row) = rows.next()? {
                    let ordinal = row.get::<_, i64>(0)? as u64;
                    let key_token: String = row.get(1)?;
                    let canonical_json: String = row.get(2)?;
                    let raw_json: String = row.get(3)?;
                    push_row(ordinal, key_token, canonical_json, raw_json)?;
                }
            }
            Some((last_key, last_ordinal)) => {
                let last_ord = last_ordinal as i64;
                // 使用 (key_token, ordinal) 行值比较确保 SQLite 走 idx_snapshot_records_key 范围扫描
                let mut stmt = self.conn.prepare_cached(
                    "SELECT ordinal, key_token, canonical_json, raw_json
                     FROM snapshot_records
                     WHERE snapshot_id = ?1
                       AND key_valid = 1
                       AND (key_token, ordinal) > (?2, ?3)
                     ORDER BY key_token ASC, ordinal ASC
                     LIMIT ?4",
                )?;
                let mut rows = stmt.query(params![&self.snapshot_id, last_key, last_ord, limit])?;
                while let Some(row) = rows.next()? {
                    let ordinal = row.get::<_, i64>(0)? as u64;
                    let key_token: String = row.get(1)?;
                    let canonical_json: String = row.get(2)?;
                    let raw_json: String = row.get(3)?;
                    push_row(ordinal, key_token, canonical_json, raw_json)?;
                }
            }
        }

        self.batches_fetched += 1;
        if fetched < self.batch_size {
            self.exhausted = true;
        }
        Ok(())
    }
}

impl Iterator for SqliteKeyGroupStream<'_> {
    type Item = Result<KeyGroup, SnapshotMergeError>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.buffer.is_empty() && !self.exhausted {
            if let Err(err) = self.fetch_next_batch() {
                return Some(Err(err));
            }
        }

        let first = self.buffer.pop_front()?;
        let key_token = first.key_token.clone();
        let mut records = vec![first];

        loop {
            while let Some(front) = self.buffer.front() {
                if front.key_token == key_token {
                    records.push(self.buffer.pop_front().unwrap());
                } else {
                    return Some(Ok(KeyGroup { key_token, records }));
                }
            }
            if self.exhausted {
                return Some(Ok(KeyGroup { key_token, records }));
            }
            if let Err(err) = self.fetch_next_batch() {
                return Some(Err(err));
            }
            if self.buffer.is_empty() {
                return Some(Ok(KeyGroup { key_token, records }));
            }
        }
    }
}

/// 读取指定快照的无效键记录（按 ordinal 升序）。
pub fn load_invalid_key_records(
    conn: &Connection,
    snapshot_id: &str,
) -> Result<Vec<InvalidKeyRecord>, SnapshotMergeError> {
    let mut stmt = conn.prepare_cached(
        "SELECT ordinal, COALESCE(key_error, '业务键无效')
         FROM snapshot_records
         WHERE snapshot_id = ?1 AND key_valid = 0
         ORDER BY ordinal ASC",
    )?;
    let rows = stmt.query_map(params![snapshot_id], |r| {
        Ok(InvalidKeyRecord {
            ordinal: r.get::<_, i64>(0)? as u64,
            error: r.get::<_, String>(1)?,
        })
    })?;
    let mut out = Vec::new();
    for item in rows {
        out.push(item?);
    }
    Ok(out)
}

/// 返回流式查询的 `EXPLAIN QUERY PLAN` 描述文本，用于验证索引走查且无全表临时排序。
pub fn explain_stream_query_plan(
    conn: &Connection,
    with_cursor: bool,
) -> Result<Vec<String>, SnapshotMergeError> {
    let sql = if with_cursor {
        "EXPLAIN QUERY PLAN
         SELECT ordinal, key_token, canonical_json, raw_json
         FROM snapshot_records
         WHERE snapshot_id = ?1
           AND key_valid = 1
           AND (key_token, ordinal) > (?2, ?3)
         ORDER BY key_token ASC, ordinal ASC
         LIMIT ?4"
    } else {
        "EXPLAIN QUERY PLAN
         SELECT ordinal, key_token, canonical_json, raw_json
         FROM snapshot_records
         WHERE snapshot_id = ?1 AND key_valid = 1
         ORDER BY key_token ASC, ordinal ASC
         LIMIT ?2"
    };

    let mut stmt = conn.prepare(sql)?;
    let mut details = Vec::new();
    if with_cursor {
        let mut rows = stmt.query(params!["snap", "k", 0i64, 100i64])?;
        while let Some(r) = rows.next()? {
            details.push(r.get::<_, String>(3)?);
        }
    } else {
        let mut rows = stmt.query(params!["snap", 100i64])?;
        while let Some(r) = rows.next()? {
            details.push(r.get::<_, String>(3)?);
        }
    }
    Ok(details)
}

/// 基于运行级 `SnapshotStore` 执行流式双快照归并，不将全表载入内存。
pub fn merge_snapshots_streaming<F>(
    store: &SnapshotStore,
    left_snapshot_id: &str,
    right_snapshot_id: &str,
    compiled: &CompiledContract,
    batch_size: usize,
    emit: F,
) -> Result<DiffSummary, SnapshotMergeError>
where
    F: FnMut(DiffItem) -> Result<(), SnapshotMergeError>,
{
    let left_meta = store
        .get_snapshot_summary(left_snapshot_id)?
        .ok_or_else(|| SnapshotMergeError::SnapshotNotFound(left_snapshot_id.to_string()))?;
    let right_meta = store
        .get_snapshot_summary(right_snapshot_id)?
        .ok_or_else(|| SnapshotMergeError::SnapshotNotFound(right_snapshot_id.to_string()))?;

    if left_meta.state == SnapshotState::Staging {
        return Err(SnapshotMergeError::SnapshotNotReady {
            snapshot_id: left_snapshot_id.to_string(),
            state: left_meta.state.as_str().to_string(),
        });
    }
    if right_meta.state == SnapshotState::Staging {
        return Err(SnapshotMergeError::SnapshotNotReady {
            snapshot_id: right_snapshot_id.to_string(),
            state: right_meta.state.as_str().to_string(),
        });
    }

    let conn = store.connection();
    let left_invalid = load_invalid_key_records(conn, left_snapshot_id)?;
    let right_invalid = load_invalid_key_records(conn, right_snapshot_id)?;

    let left_stream = SqliteKeyGroupStream::new(conn, left_snapshot_id, batch_size);
    let right_stream = SqliteKeyGroupStream::new(conn, right_snapshot_id, batch_size);

    let summary = merge_sorted_key_groups(
        left_stream,
        right_stream,
        &left_invalid,
        &right_invalid,
        left_meta.blocking_assertion_failures,
        right_meta.blocking_assertion_failures,
        compiled,
        emit,
    )?;

    summary
        .verify_row_conservation()
        .map_err(SnapshotMergeError::ConservationViolation)?;

    if summary.left_total_rows != left_meta.row_count
        || summary.right_total_rows != right_meta.row_count
    {
        return Err(SnapshotMergeError::ConservationViolation(format!(
            "归并行数与快照元数据不一致：left ({} vs {}), right ({} vs {})",
            summary.left_total_rows,
            left_meta.row_count,
            summary.right_total_rows,
            right_meta.row_count
        )));
    }

    Ok(summary)
}
