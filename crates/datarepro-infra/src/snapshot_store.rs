//! 运行级 SQLite 快照存储与离线结果分批接收（D2-01，覆盖 F07-T01、F07-T03）。
//!
//! 关键设计（对齐 ADR-03、docs/04.md 与 F07）：
//! - 每个运行拥有独立的 `snapshots.sqlite`（与 `project.sqlite` 分离），单连接归属所属工作线程；
//! - `snapshot_records` 以 `(snapshot_id, ordinal)` 为联合主键，`key_token` 仅建**非唯一索引**，保留全部重复行；
//! - 离线导出文件显式标注 `source_kind = external_export`、`commit_status = unverified`，绝不伪造已提交状态；
//! - 严格区分“仅有合法表头的有效空表”与“空文件/非法表头”。

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};

use chrono::Utc;
use datarepro_core::assertions::{evaluate_side_assertions, CanonicalRecord};
use datarepro_core::canonical::{
    canonicalize_raw_cell, canonicalize_typed_value, CanonicalValue, CompositeKey,
};
use datarepro_core::contract::{
    parse_and_validate_record_line, CommitStatus, FieldSchema, SnapshotSourceKind, SourceRef,
};
use datarepro_core::rules::CompiledContract;
use datarepro_core::tabular::{CsvReadOptions, TabularRow};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::commit_accept::AcceptedCommit;
use crate::csv_reader::{CsvReadError, CsvStreamReader};
use crate::hash::sha256_file_prefixed;
use crate::input_intake::{detect_file_kind_from_prefix, DetectedFileKind};
use crate::xlsx_reader::{read_xlsx_rows, XlsxReadError};

const INGEST_BATCH_SIZE: usize = 2_000;

/// 比较侧标识。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SnapshotSide {
    Left,
    Right,
}

impl SnapshotSide {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
        }
    }
}

/// 快照发布状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SnapshotState {
    Staging,
    StagedReady,
    Published,
}

impl SnapshotState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Staging => "staging",
            Self::StagedReady => "staged_ready",
            Self::Published => "published",
        }
    }

    pub fn parse(s: &str) -> Result<Self, String> {
        match s {
            "staging" => Ok(Self::Staging),
            "staged_ready" => Ok(Self::StagedReady),
            "published" => Ok(Self::Published),
            other => Err(format!("未知快照状态 `{other}`")),
        }
    }
}

/// 快照元信息摘要。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotSummary {
    pub snapshot_id: String,
    pub side: SnapshotSide,
    pub source_kind: SnapshotSourceKind,
    pub commit_status: CommitStatus,
    pub source_digest: String,
    pub row_count: u64,
    pub valid_key_rows: u64,
    pub invalid_key_rows: u64,
    pub duplicate_group_count: u64,
    pub duplicate_row_count: u64,
    pub conversion_error_rows: u64,
    pub blocking_assertion_failures: u64,
    pub fields: Vec<FieldSchema>,
    pub state: SnapshotState,
    pub created_at: String,
}

/// 存储在快照库中的单条记录。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredSnapshotRecord {
    pub snapshot_id: String,
    pub ordinal: u64,
    pub key_token: Option<String>,
    pub key_valid: bool,
    pub key_error: Option<String>,
    pub canonical_fields: BTreeMap<String, CanonicalValue>,
    pub raw_fields: BTreeMap<String, String>,
    /// 兼容字段：适配器给出的第一条来源；没有来源时保留旧的序号回退。
    pub source_ref: SourceRef,
    /// 适配器或离线读取实际给出的全部来源。空数组表示没有直接来源，不得当成已定位。
    pub source_refs: Vec<SourceRef>,
}

/// 离线快照接收错误。
#[derive(Debug, Error)]
pub enum SnapshotIngestError {
    #[error("输入文件不适用（空文件、无有效表头或不支持的格式）: {0}")]
    InvalidInput(String),
    #[error("缺少映射声明的必需列 `{column}`（对应规范字段 `{canonical}`）")]
    MissingRequiredColumn { column: String, canonical: String },
    #[error("注入或执行异常（暂存事务已回滚）: {0}")]
    ExecutionFailed(String),
    #[error("CSV 读取失败: {0}")]
    Csv(#[from] CsvReadError),
    #[error("XLSX 读取失败: {0}")]
    Xlsx(#[from] XlsxReadError),
    #[error("I/O 错误: {0}")]
    Io(#[from] std::io::Error),
    #[error("SQLite 错误: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("JSON 错误: {0}")]
    Json(#[from] serde_json::Error),
}

/// 运行级快照 SQLite 存储句柄（线程内独占连接）。
pub struct SnapshotStore {
    db_path: PathBuf,
    conn: Connection,
}

impl SnapshotStore {
    /// 创建或打开运行目录内的 `snapshots.sqlite`。
    pub fn open(db_path: impl AsRef<Path>) -> Result<Self, SnapshotIngestError> {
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
        init_snapshot_schema(&conn)?;
        Ok(Self { db_path, conn })
    }

    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    pub fn connection(&self) -> &Connection {
        &self.conn
    }

    pub fn connection_mut(&mut self) -> &mut Connection {
        &mut self.conn
    }

    /// 接收一份离线导出结果文件（CSV 或纯值 XLSX），按契约规范化后分批写入暂存库。
    ///
    /// - `fail_after_rows`：仅用于异常注入测试，模拟写入中途失败触发完整事务回滚；
    /// - 离线文件一律标为 `SnapshotSourceKind::ExternalExport` + `CommitStatus::Unverified`。
    pub fn ingest_external_file(
        &mut self,
        side: SnapshotSide,
        file_path: &Path,
        compiled: &CompiledContract,
        csv_options: &CsvReadOptions,
        fail_after_rows: Option<u64>,
    ) -> Result<SnapshotSummary, SnapshotIngestError> {
        if !file_path.exists() || !file_path.is_file() {
            return Err(SnapshotIngestError::InvalidInput(format!(
                "文件不存在: {}",
                file_path.display()
            )));
        }
        let file_len = fs::metadata(file_path)?.len();
        if file_len == 0 {
            return Err(SnapshotIngestError::InvalidInput(
                "文件为空（0 字节），缺少表头，不能伪装为零行有效快照".to_string(),
            ));
        }

        let mut prefix = [0u8; 512];
        let n = File::open(file_path)?.read(&mut prefix)?;
        let kind = detect_file_kind_from_prefix(&prefix[..n]);
        let source_digest =
            sha256_file_prefixed(file_path).map_err(SnapshotIngestError::ExecutionFailed)?;

        match kind {
            DetectedFileKind::CsvText => {
                let mut reader = CsvStreamReader::open_path(file_path, csv_options.clone())
                    .map_err(|e| SnapshotIngestError::InvalidInput(e.to_string()))?;
                let header_cols = reader.header().columns.clone();
                let sheet_name = reader.header().sheet_name.clone();
                self.ingest_row_iterator(
                    side,
                    SnapshotSourceKind::ExternalExport,
                    CommitStatus::Unverified,
                    &source_digest,
                    &header_cols,
                    sheet_name.as_deref(),
                    compiled,
                    fail_after_rows,
                    || {
                        reader
                            .next_row()
                            .map_err(|e| SnapshotIngestError::InvalidInput(e.to_string()))
                    },
                )
            }
            DetectedFileKind::XlsxContainer => {
                let read_out = read_xlsx_rows(file_path, None)
                    .map_err(|e| SnapshotIngestError::InvalidInput(e.to_string()))?;
                let header_cols = read_out.header.columns.clone();
                let sheet_name = read_out.header.sheet_name.clone();
                let mut iter = read_out.rows.into_iter();
                self.ingest_row_iterator(
                    side,
                    SnapshotSourceKind::ExternalExport,
                    CommitStatus::Unverified,
                    &source_digest,
                    &header_cols,
                    sheet_name.as_deref(),
                    compiled,
                    fail_after_rows,
                    || Ok(iter.next()),
                )
            }
            DetectedFileKind::UnknownBinary => Err(SnapshotIngestError::InvalidInput(
                "不支持的二进制格式（离线快照仅支持 UTF-8 CSV 或纯值 XLSX）".to_string(),
            )),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn ingest_row_iterator<F>(
        &mut self,
        side: SnapshotSide,
        source_kind: SnapshotSourceKind,
        commit_status: CommitStatus,
        source_digest: &str,
        header_cols: &[String],
        sheet_name: Option<&str>,
        compiled: &CompiledContract,
        fail_after_rows: Option<u64>,
        mut next_row: F,
    ) -> Result<SnapshotSummary, SnapshotIngestError>
    where
        F: FnMut() -> Result<Option<TabularRow>, SnapshotIngestError>,
    {
        if header_cols.is_empty() {
            return Err(SnapshotIngestError::InvalidInput(
                "表头为空，无法构造有效快照".to_string(),
            ));
        }

        let side_mapping = match side {
            SnapshotSide::Left => &compiled.contract.left_mapping,
            SnapshotSide::Right => &compiled.contract.right_mapping,
        };

        // 建立 (源列索引, 规范字段名) 映射并验证业务键列均在表头中存在
        let header_pos: BTreeMap<&str, usize> = header_cols
            .iter()
            .enumerate()
            .map(|(i, c)| (c.as_str(), i))
            .collect();

        let mut mapped_cols: Vec<(usize, String)> = Vec::new();
        let mut present_canonicals = BTreeSet::new();
        for (src_col, canon) in side_mapping {
            if let Some(&idx) = header_pos.get(src_col.as_str()) {
                mapped_cols.push((idx, canon.clone()));
                present_canonicals.insert(canon.clone());
            } else if compiled.key_set.contains(canon) {
                return Err(SnapshotIngestError::MissingRequiredColumn {
                    column: src_col.clone(),
                    canonical: canon.clone(),
                });
            }
        }
        mapped_cols.sort_by_key(|(idx, _)| *idx);

        let fields_schema: Vec<FieldSchema> = compiled
            .contract
            .fields
            .iter()
            .map(|f| FieldSchema {
                name: f.canonical_name.clone(),
                field_type: f.field_type,
                nullable: true,
            })
            .collect();
        let fields_json = serde_json::to_string(&fields_schema)?;

        let snapshot_id = format!("snp_{}_{}", side.as_str(), Uuid::new_v4().simple());
        let now = Utc::now().to_rfc3339();

        // 单一外层事务 + 内部按批准备语句写入，确保异常时 100% 原子回滚，无半成品快照可见
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO snapshots (
                snapshot_id, side, source_kind, commit_status, source_digest,
                row_count, valid_key_rows, invalid_key_rows, duplicate_group_count,
                duplicate_row_count, conversion_error_rows, blocking_assertion_failures,
                fields_json, state, created_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, 0, 0, 0, 0, 0, 0, 0, ?6, 'staging', ?7)",
            params![
                snapshot_id,
                side.as_str(),
                serde_json::to_string(&source_kind)?.trim_matches('"'),
                serde_json::to_string(&commit_status)?.trim_matches('"'),
                source_digest,
                fields_json,
                now
            ],
        )?;

        let mut row_count = 0u64;
        let mut valid_key_rows = 0u64;
        let mut invalid_key_rows = 0u64;
        let mut conversion_error_rows = 0u64;
        let mut key_counts: BTreeMap<String, u64> = BTreeMap::new();
        let mut assertion_batch: Vec<CanonicalRecord> = Vec::with_capacity(INGEST_BATCH_SIZE);
        let mut blocking_assertion_failures = 0u64;

        {
            let mut insert_rec = tx.prepare_cached(
                "INSERT INTO snapshot_records (
                    snapshot_id, ordinal, key_token, key_valid, key_error,
                    canonical_json, raw_json, source_ref_json, source_refs_json
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            )?;
            let mut insert_fail = tx.prepare_cached(
                "INSERT INTO snapshot_assertion_failures (
                    snapshot_id, ordinal, rule_id, severity, field, observed_value, reason
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )?;

            while let Some(row) = next_row()? {
                row_count += 1;
                if let Some(limit) = fail_after_rows {
                    if row_count > limit {
                        return Err(SnapshotIngestError::ExecutionFailed(format!(
                            "注入写入中断（第 {row_count} 行）"
                        )));
                    }
                }

                let mut canonical_fields = BTreeMap::new();
                let mut raw_fields = BTreeMap::new();
                let mut row_has_conv_err = false;
                let mut first_conv_err_msg: Option<String> = None;

                for (col_idx, canon_name) in &mapped_cols {
                    let cell = row.cells.get(*col_idx);
                    if let Some(c) = cell {
                        if let Some(disp) = c.display_text() {
                            raw_fields.insert(canon_name.clone(), disp);
                        }
                    }
                    if let Some(spec) = compiled.field_index.get(canon_name) {
                        match canonicalize_raw_cell(cell, spec) {
                            Ok(cv) => {
                                canonical_fields.insert(canon_name.clone(), cv);
                            }
                            Err(err) => {
                                row_has_conv_err = true;
                                if first_conv_err_msg.is_none() {
                                    first_conv_err_msg =
                                        Some(format!("{}: {}", err.field, err.message));
                                }
                                canonical_fields.insert(
                                    canon_name.clone(),
                                    CanonicalValue::Text(err.raw_value),
                                );
                            }
                        }
                    }
                }

                // 缺失字段显式补齐 Missing
                for f in &compiled.contract.fields {
                    canonical_fields
                        .entry(f.canonical_name.clone())
                        .or_insert(CanonicalValue::Missing);
                }

                if row_has_conv_err {
                    conversion_error_rows += 1;
                }

                let (key_token, key_valid, key_error) = if row_has_conv_err
                    && compiled.contract.business_keys.iter().any(|k| {
                        first_conv_err_msg
                            .as_deref()
                            .is_some_and(|m| m.starts_with(k))
                    }) {
                    invalid_key_rows += 1;
                    (None, false, first_conv_err_msg)
                } else {
                    match CompositeKey::build(&compiled.contract.business_keys, &canonical_fields) {
                        Ok(ck) => {
                            valid_key_rows += 1;
                            *key_counts.entry(ck.token.clone()).or_insert(0) += 1;
                            (Some(ck.token), true, None)
                        }
                        Err(err) => {
                            invalid_key_rows += 1;
                            (None, false, Some(err.message))
                        }
                    }
                };

                let source_ref = SourceRef {
                    sheet: sheet_name.map(str::to_string),
                    logical_row: row.logical_row,
                    physical_start_row: row.physical_start_row,
                    physical_end_row: row.physical_end_row,
                    origin_row: Some(row.logical_row),
                };
                let source_refs = vec![source_ref.clone()];

                insert_rec.execute(params![
                    snapshot_id,
                    row_count as i64,
                    key_token,
                    if key_valid { 1 } else { 0 },
                    key_error,
                    serde_json::to_string(&canonical_fields)?,
                    serde_json::to_string(&raw_fields)?,
                    serde_json::to_string(&source_ref)?,
                    serde_json::to_string(&source_refs)?,
                ])?;

                if !compiled.contract.assertions.is_empty() {
                    assertion_batch.push(CanonicalRecord {
                        ordinal: row_count,
                        fields: canonical_fields,
                    });
                    if assertion_batch.len() >= INGEST_BATCH_SIZE {
                        blocking_assertion_failures += flush_row_assertions(
                            side.as_str(),
                            &snapshot_id,
                            &assertion_batch,
                            compiled,
                            &mut insert_fail,
                        )?;
                        assertion_batch.clear();
                    }
                }
            }

            if !assertion_batch.is_empty() {
                blocking_assertion_failures += flush_row_assertions(
                    side.as_str(),
                    &snapshot_id,
                    &assertion_batch,
                    compiled,
                    &mut insert_fail,
                )?;
                assertion_batch.clear();
            }
        }

        let mut duplicate_group_count = 0u64;
        let mut duplicate_row_count = 0u64;
        for &count in key_counts.values() {
            if count > 1 {
                duplicate_group_count += 1;
                duplicate_row_count += count;
            }
        }

        tx.execute(
            "UPDATE snapshots SET
                row_count = ?2,
                valid_key_rows = ?3,
                invalid_key_rows = ?4,
                duplicate_group_count = ?5,
                duplicate_row_count = ?6,
                conversion_error_rows = ?7,
                blocking_assertion_failures = ?8,
                state = 'staged_ready'
             WHERE snapshot_id = ?1",
            params![
                snapshot_id,
                row_count as i64,
                valid_key_rows as i64,
                invalid_key_rows as i64,
                duplicate_group_count as i64,
                duplicate_row_count as i64,
                conversion_error_rows as i64,
                blocking_assertion_failures as i64,
            ],
        )?;
        tx.commit()?;

        self.get_snapshot_summary(&snapshot_id)?.ok_or_else(|| {
            SnapshotIngestError::ExecutionFailed("提交后读取快照摘要失败".to_string())
        })
    }

    /// 读取指定快照的元信息摘要。
    pub fn get_snapshot_summary(
        &self,
        snapshot_id: &str,
    ) -> Result<Option<SnapshotSummary>, SnapshotIngestError> {
        let row = self
            .conn
            .query_row(
                "SELECT snapshot_id, side, source_kind, commit_status, source_digest,
                        row_count, valid_key_rows, invalid_key_rows, duplicate_group_count,
                        duplicate_row_count, conversion_error_rows, blocking_assertion_failures,
                        fields_json, state, created_at
                 FROM snapshots WHERE snapshot_id = ?1",
                params![snapshot_id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, i64>(5)? as u64,
                        r.get::<_, i64>(6)? as u64,
                        r.get::<_, i64>(7)? as u64,
                        r.get::<_, i64>(8)? as u64,
                        r.get::<_, i64>(9)? as u64,
                        r.get::<_, i64>(10)? as u64,
                        r.get::<_, i64>(11)? as u64,
                        r.get::<_, String>(12)?,
                        r.get::<_, String>(13)?,
                        r.get::<_, String>(14)?,
                    ))
                },
            )
            .optional()?;

        let Some(r) = row else {
            return Ok(None);
        };
        let side = match r.1.as_str() {
            "left" => SnapshotSide::Left,
            "right" => SnapshotSide::Right,
            other => {
                return Err(SnapshotIngestError::ExecutionFailed(format!(
                    "未知 side `{other}`"
                )))
            }
        };
        let source_kind: SnapshotSourceKind = serde_json::from_str(&format!("\"{}\"", r.2))?;
        let commit_status: CommitStatus = serde_json::from_str(&format!("\"{}\"", r.3))?;
        let fields: Vec<FieldSchema> = serde_json::from_str(&r.12)?;
        let state = SnapshotState::parse(&r.13).map_err(SnapshotIngestError::ExecutionFailed)?;

        Ok(Some(SnapshotSummary {
            snapshot_id: r.0,
            side,
            source_kind,
            commit_status,
            source_digest: r.4,
            row_count: r.5,
            valid_key_rows: r.6,
            invalid_key_rows: r.7,
            duplicate_group_count: r.8,
            duplicate_row_count: r.9,
            conversion_error_rows: r.10,
            blocking_assertion_failures: r.11,
            fields,
            state,
            created_at: r.14,
        }))
    }

    /// 列出所有快照摘要。
    pub fn list_snapshots(&self) -> Result<Vec<SnapshotSummary>, SnapshotIngestError> {
        let mut stmt = self.conn.prepare(
            "SELECT snapshot_id FROM snapshots ORDER BY created_at ASC, snapshot_id ASC",
        )?;
        let ids: Vec<String> = stmt
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        let mut out = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(s) = self.get_snapshot_summary(&id)? {
                out.push(s);
            }
        }
        Ok(out)
    }

    /// 按业务键查询该快照下全部同键记录（验证重复行完整保留，不被覆盖）。
    pub fn find_records_by_key(
        &self,
        snapshot_id: &str,
        key_token: &str,
    ) -> Result<Vec<StoredSnapshotRecord>, SnapshotIngestError> {
        let mut stmt = self.conn.prepare(
            "SELECT snapshot_id, ordinal, key_token, key_valid, key_error,
                    canonical_json, raw_json, source_ref_json, source_refs_json
             FROM snapshot_records
             WHERE snapshot_id = ?1 AND key_valid = 1 AND key_token = ?2
             ORDER BY ordinal ASC",
        )?;
        let rows = stmt.query_map(params![snapshot_id, key_token], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)? as u64,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, i64>(3)? != 0,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, String>(6)?,
                r.get::<_, String>(7)?,
                r.get::<_, Option<String>>(8)?,
            ))
        })?;

        let mut out = Vec::new();
        for item in rows {
            let r = item?;
            let (source_ref, source_refs) = decode_stored_sources(&r.7, r.8.as_deref())?;
            out.push(StoredSnapshotRecord {
                snapshot_id: r.0,
                ordinal: r.1,
                key_token: r.2,
                key_valid: r.3,
                key_error: r.4,
                canonical_fields: serde_json::from_str(&r.5)?,
                raw_fields: serde_json::from_str(&r.6)?,
                source_ref,
                source_refs,
            });
        }
        Ok(out)
    }

    /// 按快照与输出记录号读取一条已存记录。
    pub fn get_record(
        &self,
        snapshot_id: &str,
        ordinal: u64,
    ) -> Result<Option<StoredSnapshotRecord>, SnapshotIngestError> {
        let mut stmt = self.conn.prepare(
            "SELECT snapshot_id, ordinal, key_token, key_valid, key_error,
                    canonical_json, raw_json, source_ref_json, source_refs_json
             FROM snapshot_records
             WHERE snapshot_id = ?1 AND ordinal = ?2",
        )?;
        let row = stmt
            .query_row(params![snapshot_id, ordinal as i64], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)? as u64,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, i64>(3)? != 0,
                    r.get::<_, Option<String>>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, String>(7)?,
                    r.get::<_, Option<String>>(8)?,
                ))
            })
            .optional()?;
        let Some(r) = row else {
            return Ok(None);
        };
        let (source_ref, source_refs) = decode_stored_sources(&r.7, r.8.as_deref())?;
        Ok(Some(StoredSnapshotRecord {
            snapshot_id: r.0,
            ordinal: r.1,
            key_token: r.2,
            key_valid: r.3,
            key_error: r.4,
            canonical_fields: serde_json::from_str(&r.5)?,
            raw_fields: serde_json::from_str(&r.6)?,
            source_ref,
            source_refs,
        }))
    }

    /// 将已验收的真实提交记录写入暂存快照。提交状态固定为 committed。
    pub fn ingest_accepted_commit(
        &mut self,
        side: SnapshotSide,
        accepted: &AcceptedCommit,
        compiled: &CompiledContract,
        fail_after_rows: Option<u64>,
    ) -> Result<SnapshotSummary, SnapshotIngestError> {
        let source_digest = sha256_file_prefixed(&accepted.records_path)
            .map_err(SnapshotIngestError::ExecutionFailed)?;
        if source_digest != accepted.manifest.records_digest {
            return Err(SnapshotIngestError::InvalidInput(
                "已验收记录摘要在写入前发生变化".to_string(),
            ));
        }
        let file = File::open(&accepted.records_path)?;
        let mut lines = BufReader::new(file).lines();
        let fields_schema = accepted.manifest.fields.clone();
        let fields_json = serde_json::to_string(&fields_schema)?;
        let snapshot_id = format!("snp_{}_{}", side.as_str(), Uuid::new_v4().simple());
        let now = Utc::now().to_rfc3339();
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO snapshots (
                snapshot_id, side, source_kind, commit_status, source_digest,
                row_count, valid_key_rows, invalid_key_rows, duplicate_group_count,
                duplicate_row_count, conversion_error_rows, blocking_assertion_failures,
                fields_json, state, created_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, 0, 0, 0, 0, 0, 0, 0, ?6, 'staging', ?7)",
            params![
                snapshot_id,
                side.as_str(),
                "committed_import",
                "committed",
                source_digest,
                fields_json,
                now
            ],
        )?;

        let mut row_count = 0u64;
        let mut valid_key_rows = 0u64;
        let mut invalid_key_rows = 0u64;
        let mut conversion_error_rows = 0u64;
        let mut key_counts: BTreeMap<String, u64> = BTreeMap::new();
        let mut assertion_batch: Vec<CanonicalRecord> = Vec::with_capacity(INGEST_BATCH_SIZE);
        let mut blocking_assertion_failures = 0u64;
        {
            let mut insert_rec = tx.prepare_cached(
                "INSERT INTO snapshot_records (
                    snapshot_id, ordinal, key_token, key_valid, key_error,
                    canonical_json, raw_json, source_ref_json, source_refs_json
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            )?;
            let mut insert_fail = tx.prepare_cached(
                "INSERT INTO snapshot_assertion_failures (
                    snapshot_id, ordinal, rule_id, severity, field, observed_value, reason
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )?;
            while let Some(line) = lines.next().transpose()? {
                if line.is_empty() {
                    return Err(SnapshotIngestError::InvalidInput(
                        "已验收记录文件出现空行".to_string(),
                    ));
                }
                row_count += 1;
                if fail_after_rows.is_some_and(|limit| row_count > limit) {
                    return Err(SnapshotIngestError::ExecutionFailed(format!(
                        "注入写入中断（第 {row_count} 行）"
                    )));
                }
                let record = parse_and_validate_record_line(&line)
                    .map_err(|e| SnapshotIngestError::InvalidInput(e.to_string()))?;
                if record.ordinal != row_count {
                    return Err(SnapshotIngestError::InvalidInput(format!(
                        "记录序号不连续：期望 {row_count}，实际 {}",
                        record.ordinal
                    )));
                }
                let mut canonical_fields = BTreeMap::new();
                let mut raw_fields = BTreeMap::new();
                let mut row_has_conv_err = false;
                let mut first_conv_err_msg: Option<String> = None;
                for spec in &compiled.contract.fields {
                    let typed = record.fields.get(&spec.canonical_name);
                    if let Some(value) = typed {
                        raw_fields.insert(spec.canonical_name.clone(), typed_display(value));
                    }
                    match canonicalize_typed_value(typed, spec) {
                        Ok(cv) => {
                            canonical_fields.insert(spec.canonical_name.clone(), cv);
                        }
                        Err(err) => {
                            row_has_conv_err = true;
                            if first_conv_err_msg.is_none() {
                                first_conv_err_msg =
                                    Some(format!("{}: {}", err.field, err.message));
                            }
                            canonical_fields.insert(
                                spec.canonical_name.clone(),
                                CanonicalValue::Text(err.raw_value),
                            );
                        }
                    }
                }
                if row_has_conv_err {
                    conversion_error_rows += 1;
                }
                let (key_token, key_valid, key_error) = if row_has_conv_err
                    && compiled.contract.business_keys.iter().any(|k| {
                        first_conv_err_msg
                            .as_deref()
                            .is_some_and(|m| m.starts_with(k))
                    }) {
                    invalid_key_rows += 1;
                    (None, false, first_conv_err_msg)
                } else {
                    match CompositeKey::build(&compiled.contract.business_keys, &canonical_fields) {
                        Ok(ck) => {
                            valid_key_rows += 1;
                            *key_counts.entry(ck.token.clone()).or_insert(0) += 1;
                            (Some(ck.token), true, None)
                        }
                        Err(err) => {
                            invalid_key_rows += 1;
                            (None, false, Some(err.message))
                        }
                    }
                };
                let source_refs = record.source_refs;
                let source_ref = source_refs.first().cloned().unwrap_or(SourceRef {
                    sheet: None,
                    logical_row: record.ordinal,
                    physical_start_row: record.ordinal,
                    physical_end_row: record.ordinal,
                    origin_row: None,
                });
                insert_rec.execute(params![
                    snapshot_id,
                    row_count as i64,
                    key_token,
                    if key_valid { 1 } else { 0 },
                    key_error,
                    serde_json::to_string(&canonical_fields)?,
                    serde_json::to_string(&raw_fields)?,
                    serde_json::to_string(&source_ref)?,
                    serde_json::to_string(&source_refs)?,
                ])?;
                if !compiled.contract.assertions.is_empty() {
                    assertion_batch.push(CanonicalRecord {
                        ordinal: row_count,
                        fields: canonical_fields,
                    });
                    if assertion_batch.len() >= INGEST_BATCH_SIZE {
                        blocking_assertion_failures += flush_row_assertions(
                            side.as_str(),
                            &snapshot_id,
                            &assertion_batch,
                            compiled,
                            &mut insert_fail,
                        )?;
                        assertion_batch.clear();
                    }
                }
            }
            if !assertion_batch.is_empty() {
                blocking_assertion_failures += flush_row_assertions(
                    side.as_str(),
                    &snapshot_id,
                    &assertion_batch,
                    compiled,
                    &mut insert_fail,
                )?;
            }
        }
        if row_count != accepted.manifest.row_count {
            return Err(SnapshotIngestError::InvalidInput(format!(
                "清单声明 {} 条但只收到 {} 条",
                accepted.manifest.row_count, row_count
            )));
        }
        let mut duplicate_group_count = 0u64;
        let mut duplicate_row_count = 0u64;
        for &count in key_counts.values() {
            if count > 1 {
                duplicate_group_count += 1;
                duplicate_row_count += count;
            }
        }
        tx.execute(
            "UPDATE snapshots SET
                row_count = ?2,
                valid_key_rows = ?3,
                invalid_key_rows = ?4,
                duplicate_group_count = ?5,
                duplicate_row_count = ?6,
                conversion_error_rows = ?7,
                blocking_assertion_failures = ?8,
                state = 'staged_ready'
             WHERE snapshot_id = ?1",
            params![
                snapshot_id,
                row_count as i64,
                valid_key_rows as i64,
                invalid_key_rows as i64,
                duplicate_group_count as i64,
                duplicate_row_count as i64,
                conversion_error_rows as i64,
                blocking_assertion_failures as i64,
            ],
        )?;
        tx.commit()?;
        self.get_snapshot_summary(&snapshot_id)?.ok_or_else(|| {
            SnapshotIngestError::ExecutionFailed("提交后读取快照摘要失败".to_string())
        })
    }

    /// 查询快照中实际写入的记录行数。
    pub fn count_records(&self, snapshot_id: &str) -> Result<u64, SnapshotIngestError> {
        let count: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM snapshot_records WHERE snapshot_id = ?1",
            params![snapshot_id],
            |r| r.get(0),
        )?;
        Ok(count as u64)
    }
}

fn typed_display(value: &datarepro_core::contract::TypedValue) -> String {
    use datarepro_core::contract::TypedValue;
    match value {
        TypedValue::Text(s)
        | TypedValue::Decimal(s)
        | TypedValue::Date(s)
        | TypedValue::DateTime(s) => s.clone(),
        TypedValue::Integer(i) => i.to_string(),
        TypedValue::Boolean(b) => b.to_string(),
        TypedValue::Null => "<null>".into(),
        TypedValue::Missing => "<missing>".into(),
    }
}

fn flush_row_assertions(
    side: &str,
    snapshot_id: &str,
    batch: &[CanonicalRecord],
    compiled: &CompiledContract,
    stmt: &mut rusqlite::CachedStatement<'_>,
) -> Result<u64, SnapshotIngestError> {
    // 批内先执行行级规则（唯一性断言会在全表汇总或 D2-03 处理，这里仍记录批内违规）
    let report = evaluate_side_assertions(side, batch, compiled);
    for f in &report.failures {
        let sev = serde_json::to_string(&f.severity)?;
        stmt.execute(params![
            snapshot_id,
            f.ordinal as i64,
            f.rule_id,
            sev.trim_matches('"'),
            f.field,
            f.observed_value,
            f.reason,
        ])?;
    }
    Ok(report.blocking_failure_count() as u64)
}

fn init_snapshot_schema(conn: &Connection) -> Result<(), rusqlite::Error> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS snapshots (
            snapshot_id TEXT PRIMARY KEY,
            side TEXT NOT NULL,
            source_kind TEXT NOT NULL,
            commit_status TEXT NOT NULL,
            source_digest TEXT NOT NULL,
            row_count INTEGER NOT NULL,
            valid_key_rows INTEGER NOT NULL,
            invalid_key_rows INTEGER NOT NULL,
            duplicate_group_count INTEGER NOT NULL,
            duplicate_row_count INTEGER NOT NULL,
            conversion_error_rows INTEGER NOT NULL,
            blocking_assertion_failures INTEGER NOT NULL,
            fields_json TEXT NOT NULL,
            state TEXT NOT NULL,
            created_at TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS snapshot_records (
            snapshot_id TEXT NOT NULL,
            ordinal INTEGER NOT NULL,
            key_token TEXT,
            key_valid INTEGER NOT NULL,
            key_error TEXT,
            canonical_json TEXT NOT NULL,
            raw_json TEXT NOT NULL,
            source_ref_json TEXT NOT NULL,
            source_refs_json TEXT,
            PRIMARY KEY (snapshot_id, ordinal),
            FOREIGN KEY(snapshot_id) REFERENCES snapshots(snapshot_id)
        );

        CREATE INDEX IF NOT EXISTS idx_snapshot_records_key
            ON snapshot_records(snapshot_id, key_valid, key_token, ordinal);

        CREATE TABLE IF NOT EXISTS snapshot_assertion_failures (
            snapshot_id TEXT NOT NULL,
            ordinal INTEGER NOT NULL,
            rule_id TEXT NOT NULL,
            severity TEXT NOT NULL,
            field TEXT NOT NULL,
            observed_value TEXT NOT NULL,
            reason TEXT NOT NULL,
            FOREIGN KEY(snapshot_id) REFERENCES snapshots(snapshot_id)
        );

        CREATE INDEX IF NOT EXISTS idx_snapshot_assertions_sid
            ON snapshot_assertion_failures(snapshot_id, ordinal);",
    )?;
    ensure_source_refs_column(conn)
}

fn ensure_source_refs_column(conn: &Connection) -> Result<(), rusqlite::Error> {
    let exists: i64 = conn.query_row(
        "SELECT COUNT(*) FROM pragma_table_info('snapshot_records') WHERE name = 'source_refs_json'",
        [],
        |r| r.get(0),
    )?;
    if exists == 0 {
        conn.execute(
            "ALTER TABLE snapshot_records ADD COLUMN source_refs_json TEXT",
            [],
        )?;
    }
    conn.execute(
        "UPDATE snapshot_records
         SET source_refs_json = '[' || source_ref_json || ']'
         WHERE source_refs_json IS NULL OR source_refs_json = ''",
        [],
    )?;
    Ok(())
}

fn decode_stored_sources(
    source_ref_json: &str,
    source_refs_json: Option<&str>,
) -> Result<(SourceRef, Vec<SourceRef>), SnapshotIngestError> {
    let source_ref: SourceRef = serde_json::from_str(source_ref_json)?;
    let source_refs = match source_refs_json {
        Some(raw) if !raw.is_empty() => serde_json::from_str(raw)?,
        _ => vec![source_ref.clone()],
    };
    Ok((source_ref, source_refs))
}
