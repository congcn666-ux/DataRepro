//! 用修复版 C 对已发布案例做精简样本快速验证（D5-04）。

use std::collections::BTreeMap;
use std::path::PathBuf;

use datarepro_core::candidate_verdict::CandidateVerdictKind;
use datarepro_core::canonical::{CanonicalValue, CompositeKey};
use datarepro_core::case_verify::{
    judge_full_verify, judge_quick_verify, merge_verify_scopes, CombinedVerifyJudgment,
    FullVerifyJudgment, FullVerifyObservation, OriginalStatus, QuickVerifyJudgment,
    QuickVerifyObservation,
};
use datarepro_core::contract::CommitStatus;
use datarepro_core::ExitCode;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::adapter_registry::AdapterRef;
use crate::candidate_verdict::judge_run_target;
use crate::case_pack::{load_case_pack, LoadedCasePack};
use crate::diff_store::DiffStore;
use crate::dual_compare::{run_dual_import_compare, DualImportCompareRequest};
use crate::hash::sha256_file_prefixed;
use crate::snapshot_store::SnapshotStore;

#[derive(Debug, Error)]
pub enum CaseVerifyStoreError {
    #[error("{0}")]
    Failed(String),
}

/// 快速验证请求。
#[derive(Debug, Clone)]
pub struct QuickVerifyRequest {
    pub project_dir: PathBuf,
    pub pack_dir: PathBuf,
    pub baseline_adapter: AdapterRef,
    pub candidate_adapter: AdapterRef,
    pub timeout_ms: u64,
}

/// 快速验证报告。全量始终未执行。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuickVerifyReport {
    pub case_id: String,
    pub sample_digest: String,
    pub seed_digest: String,
    pub run_id: String,
    pub judgment: QuickVerifyJudgment,
}

/// 核对案例输入与种子后，用基准 A 与修复版 C 重跑精简样本。
pub fn run_quick_verify(
    req: &QuickVerifyRequest,
) -> Result<QuickVerifyReport, CaseVerifyStoreError> {
    let loaded = load_case_pack(&req.pack_dir, None, None).map_err(|err| fail(err.to_string()))?;
    if req.baseline_adapter.fingerprint != loaded.manifest.left_adapter.fingerprint {
        return Err(fail("基准适配器指纹与案例包不一致"));
    }

    let compared = run_dual_import_compare(&DualImportCompareRequest {
        project_dir: req.project_dir.clone(),
        input_path: loaded.sample_path.clone(),
        seed_path: loaded.seed_path.clone(),
        left_adapter: req.baseline_adapter.clone(),
        right_adapter: req.candidate_adapter.clone(),
        contract_path: Some(loaded.contract_path.clone()),
        profile_id: None,
        profile_revision: None,
        baseline_label: "case-baseline".into(),
        candidate_label: "case-candidate".into(),
        request_reduce: false,
        timeout_ms: req.timeout_ms,
    });

    let (observation, run_id) = match compared {
        Ok(result) => observe_run(req, &loaded, &result.manifest, result.exit_label)?,
        Err(_) => (
            QuickVerifyObservation {
                execution_ok: false,
                target_kind: CandidateVerdictKind::Unknown,
                failed_positive_count: 0,
                positive_count: loaded.manifest.positives.len(),
                extra_change_count: 0,
                rule_failure_count: 0,
            },
            String::new(),
        ),
    };
    Ok(QuickVerifyReport {
        case_id: loaded.manifest.case_id.clone(),
        sample_digest: loaded.manifest.sample_digest.clone(),
        seed_digest: loaded.manifest.seed_digest.clone(),
        run_id,
        judgment: judge_quick_verify(&observation),
    })
}

fn observe_run(
    req: &QuickVerifyRequest,
    loaded: &LoadedCasePack,
    manifest: &crate::compare_service::CompareManifest,
    exit_label: ExitCode,
) -> Result<(QuickVerifyObservation, String), CaseVerifyStoreError> {
    let execution_ok = matches!(exit_label, ExitCode::Ok | ExitCode::BusinessFailure)
        && manifest.left_snapshot.is_some()
        && manifest.right_snapshot.is_some();
    if !execution_ok {
        return Ok((
            QuickVerifyObservation {
                execution_ok: false,
                target_kind: CandidateVerdictKind::Unknown,
                failed_positive_count: 0,
                positive_count: loaded.manifest.positives.len(),
                extra_change_count: 0,
                rule_failure_count: 0,
            },
            manifest.run_id.clone(),
        ));
    }

    let verdict = judge_run_target(
        &req.project_dir,
        &manifest.run_id,
        &loaded.manifest.forbidden,
    )
    .map_err(|err| fail(err.to_string()))?;
    let failed_positive_count = count_failed_positives(req, manifest, loaded)?;
    let extra_change_count = manifest
        .summary
        .as_ref()
        .map(|summary| summary.missing_keys + summary.added_keys + summary.modified_keys)
        .unwrap_or(0) as usize;
    let rule_failure_count = manifest
        .summary
        .as_ref()
        .map(|summary| {
            summary.left_blocking_assertion_failures + summary.right_blocking_assertion_failures
        })
        .unwrap_or(0) as usize;
    Ok((
        QuickVerifyObservation {
            execution_ok: true,
            target_kind: verdict.kind,
            failed_positive_count,
            positive_count: loaded.manifest.positives.len(),
            extra_change_count,
            rule_failure_count,
        },
        manifest.run_id.clone(),
    ))
}

fn count_failed_positives(
    req: &QuickVerifyRequest,
    manifest: &crate::compare_service::CompareManifest,
    loaded: &LoadedCasePack,
) -> Result<usize, CaseVerifyStoreError> {
    let right = manifest
        .right_snapshot
        .as_ref()
        .ok_or_else(|| fail("修复版快照不存在"))?;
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

fn sku_token(sku: &str) -> Result<String, CaseVerifyStoreError> {
    let mut fields = BTreeMap::new();
    fields.insert("sku".into(), CanonicalValue::Text(sku.into()));
    CompositeKey::build(&["sku".into()], &fields)
        .map(|key| key.token)
        .map_err(|err| fail(err.message))
}

/// 全量验证请求。`original_path` 缺失时只保留快速分项。
#[derive(Debug, Clone)]
pub struct FullVerifyRequest {
    pub project_dir: PathBuf,
    pub pack_dir: PathBuf,
    pub original_path: Option<PathBuf>,
    pub baseline_adapter: AdapterRef,
    pub candidate_adapter: AdapterRef,
    pub timeout_ms: u64,
}

/// 全量验证报告。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FullVerifyReport {
    pub case_id: String,
    pub sample_digest: String,
    pub seed_digest: String,
    pub original_digest: Option<String>,
    pub original_path: Option<PathBuf>,
    pub baseline_fingerprint: String,
    pub candidate_fingerprint: String,
    pub run_id: String,
    pub new_diff_keys: Vec<String>,
    pub quick: QuickVerifyJudgment,
    pub full: FullVerifyJudgment,
    pub combined: CombinedVerifyJudgment,
}

/// 先跑精简样本，再在匹配原件上合并全量结论。
pub fn run_full_verify(req: &FullVerifyRequest) -> Result<FullVerifyReport, CaseVerifyStoreError> {
    let loaded = load_case_pack(&req.pack_dir, None, None).map_err(|err| fail(err.to_string()))?;
    if req.baseline_adapter.fingerprint != loaded.manifest.left_adapter.fingerprint {
        return Err(fail("基准适配器指纹与案例包不一致"));
    }
    let quick = run_quick_verify(&QuickVerifyRequest {
        project_dir: req.project_dir.clone(),
        pack_dir: req.pack_dir.clone(),
        baseline_adapter: req.baseline_adapter.clone(),
        candidate_adapter: req.candidate_adapter.clone(),
        timeout_ms: req.timeout_ms,
    })?;

    let (full_obs, run_id, original_digest, new_diff_keys) = observe_full(req, &loaded)?;
    let full = judge_full_verify(&full_obs);
    let combined = merge_verify_scopes(&quick.judgment, &full);
    Ok(FullVerifyReport {
        case_id: loaded.manifest.case_id.clone(),
        sample_digest: loaded.manifest.sample_digest.clone(),
        seed_digest: loaded.manifest.seed_digest.clone(),
        original_digest,
        original_path: req.original_path.clone(),
        baseline_fingerprint: req.baseline_adapter.fingerprint.clone(),
        candidate_fingerprint: req.candidate_adapter.fingerprint.clone(),
        run_id,
        new_diff_keys,
        quick: quick.judgment,
        full,
        combined,
    })
}

fn observe_full(
    req: &FullVerifyRequest,
    loaded: &LoadedCasePack,
) -> Result<(FullVerifyObservation, String, Option<String>, Vec<String>), CaseVerifyStoreError> {
    let Some(original_path) = req.original_path.as_ref() else {
        return Ok((
            FullVerifyObservation {
                original: OriginalStatus::Missing,
                execution_ok: false,
                commit_ok: false,
                target_kind: CandidateVerdictKind::Unknown,
                failed_positive_count: 0,
                baseline_failed_positive_count: 0,
                positive_count: loaded.manifest.positives.len(),
                extra_change_count: 0,
                rule_failure_count: 0,
            },
            String::new(),
            None,
            Vec::new(),
        ));
    };
    if !original_path.is_file() {
        return Ok((
            FullVerifyObservation {
                original: OriginalStatus::Missing,
                execution_ok: false,
                commit_ok: false,
                target_kind: CandidateVerdictKind::Unknown,
                failed_positive_count: 0,
                baseline_failed_positive_count: 0,
                positive_count: loaded.manifest.positives.len(),
                extra_change_count: 0,
                rule_failure_count: 0,
            },
            String::new(),
            None,
            Vec::new(),
        ));
    }
    let original_digest =
        sha256_file_prefixed(original_path).map_err(|err| fail(err.to_string()))?;
    if original_digest == loaded.manifest.sample_digest {
        return Ok((
            FullVerifyObservation {
                original: OriginalStatus::SampleUsedAsOriginal,
                execution_ok: false,
                commit_ok: false,
                target_kind: CandidateVerdictKind::Unknown,
                failed_positive_count: 0,
                baseline_failed_positive_count: 0,
                positive_count: loaded.manifest.positives.len(),
                extra_change_count: 0,
                rule_failure_count: 0,
            },
            String::new(),
            Some(original_digest),
            Vec::new(),
        ));
    }

    let compared = run_dual_import_compare(&DualImportCompareRequest {
        project_dir: req.project_dir.clone(),
        input_path: original_path.clone(),
        seed_path: loaded.seed_path.clone(),
        left_adapter: req.baseline_adapter.clone(),
        right_adapter: req.candidate_adapter.clone(),
        contract_path: Some(loaded.contract_path.clone()),
        profile_id: None,
        profile_revision: None,
        baseline_label: "full-baseline".into(),
        candidate_label: "full-candidate".into(),
        request_reduce: false,
        timeout_ms: req.timeout_ms,
    });
    let Ok(result) = compared else {
        return Ok((
            FullVerifyObservation {
                original: OriginalStatus::Present,
                execution_ok: false,
                commit_ok: true,
                target_kind: CandidateVerdictKind::Unknown,
                failed_positive_count: 0,
                baseline_failed_positive_count: 0,
                positive_count: loaded.manifest.positives.len(),
                extra_change_count: 0,
                rule_failure_count: 0,
            },
            String::new(),
            Some(original_digest),
            Vec::new(),
        ));
    };
    let commit_ok = result.manifest.left_commit_status == CommitStatus::Committed
        && result.manifest.right_commit_status == CommitStatus::Committed
        && result.manifest.left_snapshot.is_some()
        && result.manifest.right_snapshot.is_some();
    let execution_ok =
        commit_ok && matches!(result.exit_label, ExitCode::Ok | ExitCode::BusinessFailure);
    if !execution_ok {
        return Ok((
            FullVerifyObservation {
                original: OriginalStatus::Present,
                execution_ok: false,
                commit_ok,
                target_kind: CandidateVerdictKind::Unknown,
                failed_positive_count: 0,
                baseline_failed_positive_count: 0,
                positive_count: loaded.manifest.positives.len(),
                extra_change_count: 0,
                rule_failure_count: 0,
            },
            result.manifest.run_id,
            Some(original_digest),
            Vec::new(),
        ));
    }

    let verdict = judge_run_target(
        &req.project_dir,
        &result.manifest.run_id,
        &loaded.manifest.forbidden,
    )
    .map_err(|err| fail(err.to_string()))?;
    let failed_positive_count =
        count_failed_positives_on(req, &result.manifest, loaded, SidePick::Right)?;
    let baseline_failed_positive_count =
        count_failed_positives_on(req, &result.manifest, loaded, SidePick::Left)?;
    let extra_change_count = result
        .manifest
        .summary
        .as_ref()
        .map(|summary| summary.missing_keys + summary.added_keys + summary.modified_keys)
        .unwrap_or(0) as usize;
    let rule_failure_count = result
        .manifest
        .summary
        .as_ref()
        .map(|summary| {
            summary.left_blocking_assertion_failures + summary.right_blocking_assertion_failures
        })
        .unwrap_or(0) as usize;
    let new_diff_keys = list_diff_keys(&req.project_dir, &result.manifest.run_id)?;
    Ok((
        FullVerifyObservation {
            original: OriginalStatus::Present,
            execution_ok: true,
            commit_ok: true,
            target_kind: verdict.kind,
            failed_positive_count,
            baseline_failed_positive_count,
            positive_count: loaded.manifest.positives.len(),
            extra_change_count,
            rule_failure_count,
        },
        result.manifest.run_id,
        Some(original_digest),
        new_diff_keys,
    ))
}

enum SidePick {
    Left,
    Right,
}

fn count_failed_positives_on(
    req: &FullVerifyRequest,
    manifest: &crate::compare_service::CompareManifest,
    loaded: &LoadedCasePack,
    side: SidePick,
) -> Result<usize, CaseVerifyStoreError> {
    let snapshot = match side {
        SidePick::Left => manifest.left_snapshot.as_ref(),
        SidePick::Right => manifest.right_snapshot.as_ref(),
    }
    .ok_or_else(|| fail("对照快照不存在"))?;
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
            .find_records_by_key(&snapshot.snapshot_id, &token)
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

fn list_diff_keys(
    project_dir: &std::path::Path,
    run_id: &str,
) -> Result<Vec<String>, CaseVerifyStoreError> {
    let diffs = DiffStore::open(project_dir.join("runs").join(run_id).join("diffs.sqlite"))
        .map_err(|err| fail(err.to_string()))?
        .list_all_diff_items(run_id)
        .map_err(|err| fail(err.to_string()))?;
    let mut keys = diffs
        .into_iter()
        .map(|item| item.key_token)
        .collect::<Vec<_>>();
    keys.sort();
    keys.dedup();
    Ok(keys)
}

fn fail(summary: impl Into<String>) -> CaseVerifyStoreError {
    CaseVerifyStoreError::Failed(summary.into())
}
