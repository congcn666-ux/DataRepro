//! 在新目录重读案例，用缺陷版 B 反证后发布（D5-03）。

use std::fs;
use std::path::{Path, PathBuf};

use datarepro_core::candidate_verdict::CandidateVerdictKind;
use datarepro_core::canonical::{CanonicalValue, CompositeKey};
use datarepro_core::case_publish::{allow_case_publish, ReverseCheckObservation};
use datarepro_core::ExitCode;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::adapter_registry::AdapterRef;
use crate::candidate_verdict::judge_run_target;
use crate::case_pack::{load_case_pack, LoadedCasePack};
use crate::dual_compare::run_dual_import_compare;
use crate::dual_compare::DualImportCompareRequest;
use crate::snapshot_store::SnapshotStore;

#[derive(Debug, Error)]
pub enum CasePublishStoreError {
    #[error("{0}")]
    Failed(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

/// 发布案例请求。
#[derive(Debug, Clone)]
pub struct PublishCaseRequest {
    pub project_dir: PathBuf,
    pub pack_dir: PathBuf,
    pub work_dir: PathBuf,
    pub publish_dir: PathBuf,
    pub case_id: String,
    pub left_adapter: AdapterRef,
    pub right_adapter: AdapterRef,
    pub timeout_ms: u64,
}

/// 发布结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublishCaseReport {
    pub case_id: String,
    pub published_path: PathBuf,
    pub reverse_run_id: String,
    pub target_hit: bool,
    pub failed_positive_count: usize,
    pub positive_count: usize,
}

/// 新目录重读案例，缺陷版精确复现后发布。已有目录拒绝覆盖。
pub fn publish_case_pack(
    req: &PublishCaseRequest,
) -> Result<PublishCaseReport, CasePublishStoreError> {
    if req.publish_dir.exists() {
        return Err(fail(format!("案例 `{}` 已发布，拒绝覆盖", req.case_id)));
    }
    if req.work_dir.exists() {
        return Err(fail(format!(
            "反证工作目录已存在: {}",
            req.work_dir.display()
        )));
    }
    copy_pack_files(&req.pack_dir, &req.work_dir)?;
    let loaded = load_case_pack(
        &req.work_dir,
        Some(&req.left_adapter.alias),
        Some(&req.right_adapter.alias),
    )
    .map_err(|err| fail(err.to_string()))?;
    if loaded.manifest.left_adapter.fingerprint != req.left_adapter.fingerprint
        || loaded.manifest.right_adapter.fingerprint != req.right_adapter.fingerprint
    {
        return Err(fail("重绑适配器指纹与案例包不一致"));
    }

    let observation = run_reverse_check(req, &loaded)?;
    allow_case_publish(&observation.0).map_err(|err| fail(err.to_string()))?;

    copy_pack_files(&req.work_dir, &req.publish_dir)?;
    Ok(PublishCaseReport {
        case_id: req.case_id.clone(),
        published_path: req.publish_dir.clone(),
        reverse_run_id: observation.1,
        target_hit: observation.0.target_hit,
        failed_positive_count: observation.0.failed_positive_count,
        positive_count: observation.0.positive_count,
    })
}

fn run_reverse_check(
    req: &PublishCaseRequest,
    loaded: &LoadedCasePack,
) -> Result<(ReverseCheckObservation, String), CasePublishStoreError> {
    let positive_count = loaded.manifest.positives.len();
    let forbidden_count = loaded.manifest.forbidden.conditions.len();
    let compared = run_dual_import_compare(&DualImportCompareRequest {
        project_dir: req.project_dir.clone(),
        input_path: loaded.sample_path.clone(),
        seed_path: loaded.seed_path.clone(),
        left_adapter: req.left_adapter.clone(),
        right_adapter: req.right_adapter.clone(),
        contract_path: Some(loaded.contract_path.clone()),
        profile_id: None,
        profile_revision: None,
        baseline_label: "case-baseline".into(),
        candidate_label: "case-defect".into(),
        request_reduce: false,
        timeout_ms: req.timeout_ms,
    });
    let Ok(result) = compared else {
        return Ok((
            ReverseCheckObservation {
                execution_ok: false,
                target_hit: false,
                failed_positive_count: 0,
                positive_count,
                forbidden_count,
            },
            String::new(),
        ));
    };
    let execution_ok = matches!(result.exit_label, ExitCode::Ok | ExitCode::BusinessFailure)
        && result.manifest.left_snapshot.is_some()
        && result.manifest.right_snapshot.is_some();
    if !execution_ok {
        return Ok((
            ReverseCheckObservation {
                execution_ok: false,
                target_hit: false,
                failed_positive_count: 0,
                positive_count,
                forbidden_count,
            },
            result.manifest.run_id,
        ));
    }

    let verdict = judge_run_target(
        &req.project_dir,
        &result.manifest.run_id,
        &loaded.manifest.forbidden,
    )
    .map_err(|err| fail(err.to_string()))?;
    let failed_positive_count = count_failed_positives(req, &result.manifest, loaded)?;
    Ok((
        ReverseCheckObservation {
            execution_ok: true,
            target_hit: verdict.kind == CandidateVerdictKind::Hit,
            failed_positive_count,
            positive_count,
            forbidden_count,
        },
        result.manifest.run_id,
    ))
}

fn count_failed_positives(
    req: &PublishCaseRequest,
    manifest: &crate::compare_service::CompareManifest,
    loaded: &LoadedCasePack,
) -> Result<usize, CasePublishStoreError> {
    let right = manifest
        .right_snapshot
        .as_ref()
        .ok_or_else(|| fail("缺陷版快照不存在"))?;
    let db = match &manifest.snapshots_db_relative_path {
        Some(rel) => req.project_dir.join(rel),
        None => req
            .project_dir
            .join("runs")
            .join(&manifest.run_id)
            .join("snapshots.sqlite"),
    };
    let store = SnapshotStore::open(&db).map_err(|err| fail(err.to_string()))?;
    let mut failed = 0usize;
    for expected in &loaded.manifest.positives {
        let token = sku_token(&expected.sku)?;
        let rows = store
            .find_records_by_key(&right.snapshot_id, &token)
            .map_err(|err| fail(err.to_string()))?;
        let matched = rows.len() == 1
            && matches!(
                rows[0].canonical_fields.get("qty"),
                Some(CanonicalValue::Integer(qty)) if *qty == expected.qty
            );
        if !matched {
            failed += 1;
        }
    }
    Ok(failed)
}

fn copy_pack_files(src: &Path, dst: &Path) -> Result<(), CasePublishStoreError> {
    if !src.is_dir() {
        return Err(fail(format!("待发布案例包不存在: {}", src.display())));
    }
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        if entry.path().is_file() {
            fs::copy(entry.path(), dst.join(entry.file_name()))?;
        }
    }
    Ok(())
}

fn sku_token(sku: &str) -> Result<String, CasePublishStoreError> {
    let mut fields = std::collections::BTreeMap::new();
    fields.insert("sku".into(), CanonicalValue::Text(sku.into()));
    CompositeKey::build(&["sku".into()], &fields)
        .map(|key| key.token)
        .map_err(|err| fail(err.message))
}

fn fail(summary: impl Into<String>) -> CasePublishStoreError {
    CasePublishStoreError::Failed(summary.into())
}
