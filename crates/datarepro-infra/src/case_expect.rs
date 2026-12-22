//! 从已复验约简样本和基准快照固化案例预期（D5-01）。

use std::fs;
use std::path::{Path, PathBuf};

use datarepro_core::assertions::{evaluate_side_assertions, CanonicalRecord};
use datarepro_core::canonical::{CanonicalValue, CompositeKey};
use datarepro_core::case_expect::{
    freeze_case_expectation, BaselineConfirmation, CaseBinding, CaseDraftKind,
    CaseExpectationDraft, CaseExpectationRequest, CaseSampleStatus, PositiveExpectation,
};
use datarepro_core::rules::{compile_contract, CompareContract};
use thiserror::Error;

use crate::adapter_registry::AdapterRef;
use crate::compare_service::CompareManifest;
use crate::hash::sha256_file_prefixed;
use crate::project_store::ProjectStore;
use crate::snapshot_store::SnapshotStore;
use crate::target_store::load_run_target;

#[derive(Debug, Error)]
pub enum CaseExpectStoreError {
    #[error("{0}")]
    Failed(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

/// 从真实运行提取正向预期的请求。
#[derive(Debug, Clone)]
pub struct ExtractCaseExpectationRequest {
    pub project_dir: PathBuf,
    pub parent_run_id: String,
    pub sample_path: PathBuf,
    pub independently_rechecked: bool,
    pub stable: bool,
    pub confirmation: BaselineConfirmation,
    pub required_positives: Vec<PositiveExpectation>,
    pub left_adapter: AdapterRef,
    pub right_adapter: AdapterRef,
    pub draft_path: PathBuf,
}

/// 读取基准 A 的独立货号与数量，结合复验状态冻结预期草稿。
pub fn extract_and_freeze_case_expectation(
    req: &ExtractCaseExpectationRequest,
) -> Result<CaseExpectationDraft, CaseExpectStoreError> {
    if !req.sample_path.is_file() {
        return Err(fail(format!(
            "约简样本不存在: {}",
            req.sample_path.display()
        )));
    }
    let sample_digest =
        sha256_file_prefixed(&req.sample_path).map_err(CaseExpectStoreError::Failed)?;
    let manifest = load_manifest(&req.project_dir, &req.parent_run_id)?;
    let target = load_run_target(&req.project_dir, &req.parent_run_id)
        .map_err(|err| fail(err.to_string()))?;
    let left = manifest
        .left_snapshot
        .as_ref()
        .ok_or_else(|| fail("基准侧快照不存在，不能提取正向预期"))?;

    let (project, _) = ProjectStore::open(&req.project_dir).map_err(|err| fail(err.to_string()))?;
    let run = project
        .get_frozen_run(&req.parent_run_id)
        .map_err(|err| fail(err.to_string()))?;
    let revision = project
        .get_profile_revision(&run.profile_id, run.profile_revision)
        .map_err(|err| fail(err.to_string()))?;
    let contract: CompareContract = serde_json::from_str(&revision.config_json)?;
    let compiled = compile_contract(&contract).map_err(|errs| {
        fail(
            errs.iter()
                .map(|item| format!("{}: {}", item.field_path, item.message))
                .collect::<Vec<_>>()
                .join("; "),
        )
    })?;

    let snapshots_db = match &manifest.snapshots_db_relative_path {
        Some(rel) => req.project_dir.join(rel),
        None => req
            .project_dir
            .join("runs")
            .join(&req.parent_run_id)
            .join("snapshots.sqlite"),
    };
    let store = SnapshotStore::open(&snapshots_db).map_err(|err| fail(err.to_string()))?;
    let summary = store
        .get_snapshot_summary(&left.snapshot_id)
        .map_err(|err| fail(err.to_string()))?
        .ok_or_else(|| fail("基准侧快照摘要不存在"))?;

    let mut positives = Vec::new();
    for expected in &req.required_positives {
        let token = sku_token(&expected.sku)?;
        let rows = store
            .find_records_by_key(&left.snapshot_id, &token)
            .map_err(|err| fail(err.to_string()))?;
        if rows.len() != 1 {
            continue;
        }
        let qty = match rows[0].canonical_fields.get("qty") {
            Some(CanonicalValue::Integer(value)) => *value,
            _ => continue,
        };
        positives.push(PositiveExpectation {
            sku: expected.sku.clone(),
            qty,
        });
    }

    let mut baseline_records = Vec::new();
    for ordinal in 1..=summary.row_count {
        if let Some(record) = store
            .get_record(&left.snapshot_id, ordinal)
            .map_err(|err| fail(err.to_string()))?
        {
            baseline_records.push(CanonicalRecord {
                ordinal: record.ordinal,
                fields: record.canonical_fields,
            });
        }
    }
    let assertion = evaluate_side_assertions("A", &baseline_records, &compiled);
    let mut baseline_rule_failures = assertion
        .failures
        .iter()
        .map(|item| item.reason.clone())
        .collect::<Vec<_>>();
    if summary.blocking_assertion_failures > 0 && baseline_rule_failures.is_empty() {
        baseline_rule_failures.push(format!(
            "基准快照记录了 {} 条阻断规则失败",
            summary.blocking_assertion_failures
        ));
    }

    let seed_digest = run
        .seed_digest
        .unwrap_or_else(|| manifest.profile_digest.clone());

    let draft = freeze_case_expectation(&CaseExpectationRequest {
        sample: CaseSampleStatus {
            independently_rechecked: req.independently_rechecked,
            stable: req.stable,
            sample_digest: sample_digest.clone(),
        },
        binding: CaseBinding {
            sample_digest,
            profile_digest: manifest.profile_digest,
            seed_digest,
            left_build: req.left_adapter.fingerprint.clone(),
            right_build: req.right_adapter.fingerprint.clone(),
        },
        positives,
        forbidden: target,
        confirmation: req.confirmation.clone(),
        baseline_rule_failures,
        required_positives: req.required_positives.clone(),
    })
    .map_err(|err| fail(err.to_string()))?;

    if let Some(parent) = req.draft_path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&req.draft_path, serde_json::to_vec_pretty(&draft)?)?;
    Ok(draft)
}

pub fn draft_is_formal(draft: &CaseExpectationDraft) -> bool {
    draft.kind == CaseDraftKind::Formal
}

fn load_manifest(
    project_dir: &Path,
    run_id: &str,
) -> Result<CompareManifest, CaseExpectStoreError> {
    let path = project_dir
        .join("runs")
        .join(run_id)
        .join("compare_manifest.json");
    if !path.is_file() {
        return Err(fail("运行尚未完成比较，不能固化预期"));
    }
    Ok(serde_json::from_slice(&fs::read(path)?)?)
}

fn sku_token(sku: &str) -> Result<String, CaseExpectStoreError> {
    let mut fields = std::collections::BTreeMap::new();
    fields.insert("sku".into(), CanonicalValue::Text(sku.into()));
    CompositeKey::build(&["sku".into()], &fields)
        .map(|key| key.token)
        .map_err(|err| fail(err.message))
}

fn fail(summary: impl Into<String>) -> CaseExpectStoreError {
    CaseExpectStoreError::Failed(summary.into())
}
