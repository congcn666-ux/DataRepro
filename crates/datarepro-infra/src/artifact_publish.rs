//! 本地快照验收、同卷原子发布清单与孤立清单/半成品恢复（D2-02）。

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use chrono::Utc;
use datarepro_core::contract::{CommitStatus, FieldSchema, SnapshotSourceKind};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::hash::sha256_file_prefixed;
use crate::project_store::ProjectStore;
use crate::snapshot_store::{SnapshotSide, SnapshotState, SnapshotStore};

/// 已发布的运行级快照制品清单（原子落盘于 `runs/<run_id>/`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublishedSnapshotManifest {
    pub protocol: u32,
    pub artifact_id: String,
    pub run_id: String,
    pub snapshot_id: String,
    pub side: SnapshotSide,
    pub source_kind: SnapshotSourceKind,
    pub commit_status: CommitStatus,
    pub row_count: u64,
    pub fields: Vec<FieldSchema>,
    pub records_digest: String,
    pub db_relative_path: String,
    pub published_at: String,
}

/// 项目索引中的制品登记记录。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexedArtifact {
    pub artifact_id: String,
    pub run_id: String,
    pub artifact_type: String,
    pub relative_path: String,
    pub size_bytes: u64,
    pub digest: String,
    pub created_at: String,
}

/// 测试用中断注入点。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PublishInterruptPoint {
    BeforeCommit,
    AfterManifestBeforeIndex,
}

/// 启动对账恢复报告。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactReconcileReport {
    pub cleaned_temp_files: Vec<String>,
    pub reconciled_artifact_ids: Vec<String>,
    pub rejected_corrupted_manifests: Vec<String>,
}

/// 制品发布与核验错误。
#[derive(Debug, Error)]
pub enum ArtifactPublishError {
    #[error("快照验收不匹配（拒绝发布）: {0}")]
    VerificationMismatch(String),
    #[error("发布流程在 `{0}` 阶段中断")]
    Interrupted(&'static str),
    #[error("快照不存在: {0}")]
    SnapshotNotFound(String),
    #[error("I/O 错误: {0}")]
    Io(#[from] std::io::Error),
    #[error("SQLite 错误: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("JSON 错误: {0}")]
    Json(#[from] serde_json::Error),
}

/// 确保项目索引包含 `artifacts` 表（幂等）。
pub fn ensure_artifacts_table(project: &ProjectStore) -> Result<(), ArtifactPublishError> {
    project.connection().execute_batch(
        "CREATE TABLE IF NOT EXISTS artifacts (
            artifact_id TEXT PRIMARY KEY,
            run_id TEXT NOT NULL,
            artifact_type TEXT NOT NULL,
            relative_path TEXT NOT NULL,
            size_bytes INTEGER NOT NULL,
            digest TEXT NOT NULL,
            created_at TEXT NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_artifacts_run ON artifacts(run_id);",
    )?;
    Ok(())
}

/// 计算快照库内指定 `snapshot_id` 全部记录（按 `ordinal` 升序）的确定性 SHA-256 摘要。
pub fn compute_snapshot_records_digest(
    snapshot_store: &SnapshotStore,
    snapshot_id: &str,
) -> Result<(u64, String), ArtifactPublishError> {
    let mut stmt = snapshot_store.connection().prepare(
        "SELECT ordinal, canonical_json, source_ref_json
         FROM snapshot_records
         WHERE snapshot_id = ?1
         ORDER BY ordinal ASC",
    )?;
    let mut rows = stmt.query(params![snapshot_id])?;
    let mut hasher = Sha256::new();
    let mut count = 0u64;
    while let Some(r) = rows.next()? {
        let ord: i64 = r.get(0)?;
        let canon: String = r.get(1)?;
        let src: String = r.get(2)?;
        hasher.update(ord.to_le_bytes());
        hasher.update(canon.as_bytes());
        hasher.update(b"\n");
        hasher.update(src.as_bytes());
        hasher.update(b"\n");
        count += 1;
    }
    let hex = encode_lower_hex(&hasher.finalize());
    Ok((count, format!("sha256:{hex}")))
}

/// 验收暂存快照、同卷原子发布清单，最后幂等登记项目索引。
pub fn publish_staged_snapshot(
    project: &ProjectStore,
    snapshot_store: &mut SnapshotStore,
    run_id: &str,
    snapshot_id: &str,
    interrupt: Option<PublishInterruptPoint>,
) -> Result<PublishedSnapshotManifest, ArtifactPublishError> {
    ensure_artifacts_table(project)?;

    let summary = snapshot_store
        .get_snapshot_summary(snapshot_id)
        .map_err(|e| ArtifactPublishError::VerificationMismatch(e.to_string()))?
        .ok_or_else(|| ArtifactPublishError::SnapshotNotFound(snapshot_id.to_string()))?;

    if summary.fields.is_empty() {
        return Err(ArtifactPublishError::VerificationMismatch(
            "快照字段定义为空".to_string(),
        ));
    }

    // 1. 复核记录数与确定性内容摘要
    let (actual_count, records_digest) =
        compute_snapshot_records_digest(snapshot_store, snapshot_id)?;
    if actual_count != summary.row_count {
        return Err(ArtifactPublishError::VerificationMismatch(format!(
            "快照声明行数 {} 与实际记录数 {} 不符",
            summary.row_count, actual_count
        )));
    }

    let run_dir = project.root().join("runs").join(run_id);
    fs::create_dir_all(&run_dir)?;

    let artifact_id = format!("art_{run_id}_{}", summary.side.as_str());
    let manifest_filename = format!("snapshot_{}_manifest.json", summary.side.as_str());
    let manifest_tmp = run_dir.join(format!("{manifest_filename}.tmp"));
    let manifest_final = run_dir.join(&manifest_filename);
    let rel_manifest = format!("runs/{run_id}/{manifest_filename}");
    let rel_db = relative_to_project(project.root(), snapshot_store.db_path());

    // 先写暂存清单文件（若在提交前中断，仅留 .tmp 且快照状态仍未 published）
    let manifest = PublishedSnapshotManifest {
        protocol: 1,
        artifact_id: artifact_id.clone(),
        run_id: run_id.to_string(),
        snapshot_id: snapshot_id.to_string(),
        side: summary.side,
        source_kind: summary.source_kind,
        commit_status: summary.commit_status,
        row_count: summary.row_count,
        fields: summary.fields,
        records_digest,
        db_relative_path: rel_db,
        published_at: Utc::now().to_rfc3339(),
    };
    let manifest_bytes = serde_json::to_vec_pretty(&manifest)?;
    {
        let mut f = File::create(&manifest_tmp)?;
        f.write_all(&manifest_bytes)?;
        f.sync_all()?;
    }

    if interrupt == Some(PublishInterruptPoint::BeforeCommit) {
        return Err(ArtifactPublishError::Interrupted("before_commit"));
    }

    // 2. 提交快照发布态
    snapshot_store.connection().execute(
        "UPDATE snapshots SET state = ?2 WHERE snapshot_id = ?1",
        params![snapshot_id, SnapshotState::Published.as_str()],
    )?;

    // 3. 同卷原子 rename 发布清单
    fs::rename(&manifest_tmp, &manifest_final)?;

    if interrupt == Some(PublishInterruptPoint::AfterManifestBeforeIndex) {
        return Err(ArtifactPublishError::Interrupted(
            "after_manifest_before_index",
        ));
    }

    // 4. 登记项目索引（晚于落盘，且幂等不重复登记）
    register_artifact_index(project, &manifest, &manifest_final, &rel_manifest)?;
    Ok(manifest)
}

/// 列出项目索引中某运行已登记的制品。
pub fn list_indexed_artifacts(
    project: &ProjectStore,
    run_id: &str,
) -> Result<Vec<IndexedArtifact>, ArtifactPublishError> {
    ensure_artifacts_table(project)?;
    let mut stmt = project.connection().prepare(
        "SELECT artifact_id, run_id, artifact_type, relative_path, size_bytes, digest, created_at
         FROM artifacts WHERE run_id = ?1 ORDER BY artifact_id ASC",
    )?;
    let rows = stmt.query_map(params![run_id], |r| {
        Ok(IndexedArtifact {
            artifact_id: r.get(0)?,
            run_id: r.get(1)?,
            artifact_type: r.get(2)?,
            relative_path: r.get(3)?,
            size_bytes: r.get::<_, i64>(4)? as u64,
            digest: r.get(5)?,
            created_at: r.get(6)?,
        })
    })?;
    let mut out = Vec::new();
    for item in rows {
        out.push(item?);
    }
    Ok(out)
}

/// 启动检查：清理未发布的 `.tmp` 半成品，核验并幂等补登记已落盘但尚未入索引的孤立清单。
pub fn reconcile_run_artifacts(
    project: &ProjectStore,
    run_id: &str,
) -> Result<ArtifactReconcileReport, ArtifactPublishError> {
    ensure_artifacts_table(project)?;
    let mut report = ArtifactReconcileReport::default();
    let run_dir = project.root().join("runs").join(run_id);
    if !run_dir.exists() {
        return Ok(report);
    }

    for entry in fs::read_dir(&run_dir)? {
        let entry = entry?;
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();

        // 1. 清理半成品 .tmp
        if name.ends_with(".tmp") {
            let _ = fs::remove_file(&path);
            report.cleaned_temp_files.push(name);
            continue;
        }

        // 2. 核验正式发布的快照清单
        if name.starts_with("snapshot_") && name.ends_with("_manifest.json") {
            let raw = match fs::read_to_string(&path) {
                Ok(s) => s,
                Err(_) => {
                    report.rejected_corrupted_manifests.push(name);
                    continue;
                }
            };
            let manifest: PublishedSnapshotManifest = match serde_json::from_str(&raw) {
                Ok(m) => m,
                Err(_) => {
                    report.rejected_corrupted_manifests.push(name);
                    continue;
                }
            };

            // 重新打开快照库核对实际行数与摘要，不匹配则拒绝登记
            let db_path = project.root().join(&manifest.db_relative_path);
            let verified = SnapshotStore::open(&db_path).ok().and_then(|snap_store| {
                let (actual_count, actual_digest) =
                    compute_snapshot_records_digest(&snap_store, &manifest.snapshot_id).ok()?;
                let summary = snap_store
                    .get_snapshot_summary(&manifest.snapshot_id)
                    .ok()??;
                if summary.state == SnapshotState::Published
                    && actual_count == manifest.row_count
                    && actual_digest == manifest.records_digest
                {
                    Some(true)
                } else {
                    Some(false)
                }
            });

            if verified == Some(true) {
                let rel_manifest = format!("runs/{run_id}/{name}");
                let inserted = register_artifact_index(project, &manifest, &path, &rel_manifest)?;
                if inserted {
                    report.reconciled_artifact_ids.push(manifest.artifact_id);
                }
            } else {
                report.rejected_corrupted_manifests.push(name);
            }
        }
    }

    report.cleaned_temp_files.sort();
    report.reconciled_artifact_ids.sort();
    report.rejected_corrupted_manifests.sort();
    Ok(report)
}

fn register_artifact_index(
    project: &ProjectStore,
    manifest: &PublishedSnapshotManifest,
    manifest_path: &Path,
    relative_path: &str,
) -> Result<bool, ArtifactPublishError> {
    let size_bytes = fs::metadata(manifest_path)?.len();
    let digest =
        sha256_file_prefixed(manifest_path).map_err(ArtifactPublishError::VerificationMismatch)?;
    let affected = project.connection().execute(
        "INSERT OR IGNORE INTO artifacts (
            artifact_id, run_id, artifact_type, relative_path, size_bytes, digest, created_at
         ) VALUES (?1, ?2, 'snapshot_manifest', ?3, ?4, ?5, ?6)",
        params![
            manifest.artifact_id,
            manifest.run_id,
            relative_path,
            size_bytes as i64,
            digest,
            manifest.published_at,
        ],
    )?;
    Ok(affected > 0)
}

fn relative_to_project(project_root: &Path, target: &Path) -> String {
    target
        .strip_prefix(project_root)
        .unwrap_or(target)
        .to_string_lossy()
        .replace('\\', "/")
}

fn encode_lower_hex(bytes: &[u8]) -> String {
    const LUT: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(LUT[(b >> 4) as usize] as char);
        out.push(LUT[(b & 0x0f) as usize] as char);
    }
    out
}

/// 便捷构造运行的快照库路径。
pub fn run_snapshot_db_path(project_root: &Path, run_id: &str) -> PathBuf {
    project_root
        .join("runs")
        .join(run_id)
        .join("snapshots.sqlite")
}
