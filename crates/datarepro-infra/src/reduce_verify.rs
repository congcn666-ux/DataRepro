//! 约简搜索、逐行复检与磁盘独立重放（D4-09）。
//!
//! 搜索可用缓存。逐行复检和最终两轮重放绕过缓存。分开输出最小性与稳定复现结论。

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use datarepro_core::baseline::BaselineDecisionKind;
use datarepro_core::candidate_cache::{CacheScope, CandidateCache};
use datarepro_core::candidate_verdict::{CandidateVerdict, CandidateVerdictKind};
use datarepro_core::chunk_search::SearchTrial;
use datarepro_core::prescreen::{
    run_budgeted_strategy_search, select_affected_key_rows, PrescreenRecord, ReduceStrategy,
};
use datarepro_core::reduce_budget::{ReduceBudget, ReduceCheckpoint, ReduceStopReason};
use datarepro_core::row_recheck::{
    decide_stability, recheck_rows, MinimalityKind, ReplayObservation, RowRecheckResult,
    StabilityDecision,
};
use datarepro_core::rules::{compile_contract, CompareContract};
use datarepro_core::tabular::CsvReadOptions;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::baseline_check::{run_baseline_check, BaselineCheckReport, BaselineCheckRequest};
use crate::candidate_rebuild::{rebuild_csv_candidate, CandidateRowMap};
use crate::candidate_verdict::judge_run_target;
use crate::csv_reader::CsvStreamReader;
use crate::diff_store::DiffStore;
use crate::dual_compare::{run_dual_import_compare, DualImportCompareRequest};
use crate::hash::{sha256_file_prefixed, sha256_prefixed};
use crate::project_store::ProjectStore;
use crate::source_trace::index_csv_input_keys;

#[derive(Debug, Error)]
pub enum ReduceVerifyError {
    #[error("{0}")]
    Failed(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

/// 一次约简核验请求。
#[derive(Debug, Clone)]
pub struct ReduceVerifyRequest {
    pub baseline: BaselineCheckRequest,
    pub budget: ReduceBudget,
    pub cache_enabled: bool,
    pub strategy: ReduceStrategy,
}

/// 一次独立重放记录。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReplayRun {
    pub run_id: String,
    pub verdict: CandidateVerdict,
}

/// 约简核验证据。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReduceVerifyReport {
    pub baseline: BaselineCheckReport,
    pub strategy: ReduceStrategy,
    pub prescreen: PrescreenRecord,
    pub search_best_rows: Vec<u64>,
    pub search_judgments: u64,
    pub search_trials: Vec<SearchTrial>,
    pub cache_enabled: bool,
    pub search_logical_judgments: u64,
    pub search_cache_hits: u64,
    pub search_process_launches: u64,
    pub verdict_hits: u64,
    pub verdict_misses: u64,
    pub verdict_unknowns: u64,
    pub product_path: PathBuf,
    pub product_digest: String,
    pub mapping: Vec<CandidateRowMap>,
    pub recheck: Option<RowRecheckResult>,
    pub replay_first: Option<ReplayRun>,
    pub replay_second: Option<ReplayRun>,
    pub stability: Option<StabilityDecision>,
    pub checkpoint: ReduceCheckpoint,
    pub stop_reason: ReduceStopReason,
    pub success: bool,
}

/// 基线通过后搜索、逐行复检，并对磁盘成品独立重放两轮。
pub fn run_reduce_verify(
    req: &ReduceVerifyRequest,
) -> Result<ReduceVerifyReport, ReduceVerifyError> {
    fs::create_dir_all(&req.baseline.work_dir)?;
    let baseline = run_baseline_check(&req.baseline)
        .map_err(|err| ReduceVerifyError::Failed(err.to_string()))?;
    if baseline.decision.kind != BaselineDecisionKind::AllowSearch {
        return Err(ReduceVerifyError::Failed(format!(
            "基线未允许搜索: {}",
            baseline.decision.reason
        )));
    }

    let original_digest = baseline.original_digest.clone();
    let rows = csv_logical_rows(&req.baseline.original_path, &req.baseline.csv_options)?;
    let target_digest = sha256_prefixed(
        &serde_json::to_vec(&req.baseline.target).map_err(ReduceVerifyError::Json)?,
    );
    let scope = CacheScope {
        original_digest: original_digest.clone(),
        writer: "csv-v1".into(),
        left_build: req.baseline.left_adapter.fingerprint.clone(),
        right_build: req.baseline.right_adapter.fingerprint.clone(),
        seed_digest: req.baseline.target.binding.seed_digest.clone(),
        target_digest,
        profile_digest: req.baseline.target.binding.profile_digest.clone(),
    };

    let started = Instant::now();
    let mut cache = if req.cache_enabled {
        CandidateCache::default()
    } else {
        CandidateCache::disabled()
    };
    let prescreened_rows = if req.strategy == ReduceStrategy::PrescreenChunk {
        compute_prescreened_rows(req)?
    } else {
        None
    };
    let mut seq = 0_u64;
    let strategy_result = run_budgeted_strategy_search(
        req.strategy,
        &rows,
        prescreened_rows.as_deref(),
        &scope,
        &mut cache,
        req.budget,
        || started.elapsed().as_millis() as u64,
        || false,
        |candidate| {
            seq += 1;
            match judge_rows(req, candidate, seq) {
                Ok((verdict, _, _)) => (verdict.kind, 2),
                Err(_) => (CandidateVerdictKind::Unknown, 2),
            }
        },
    );
    let search = strategy_result.search;
    let prescreen = strategy_result.prescreen;

    let search_stats = cache.stats();
    let (verdict_hits, verdict_misses, verdict_unknowns) = count_verdicts(&search.trials);

    if search.stop_reason != ReduceStopReason::SearchFinished {
        let product_path = req.baseline.work_dir.join("final.csv");
        let rebuilt = rebuild_csv_candidate(
            &req.baseline.original_path,
            &product_path,
            &search.best_rows,
            &req.baseline.csv_options,
        )
        .map_err(|err| ReduceVerifyError::Failed(err.to_string()))?;
        let mut checkpoint = search.checkpoint.clone();
        checkpoint.fingerprint = rebuilt.output_digest.clone();
        checkpoint.independently_rechecked = false;
        checkpoint.row_minimal = false;
        checkpoint.success = false;
        if sha256_file_prefixed(&req.baseline.original_path).map_err(ReduceVerifyError::Failed)?
            != original_digest
        {
            return Err(ReduceVerifyError::Failed(
                "约简核验后原件摘要发生变化".into(),
            ));
        }
        return Ok(ReduceVerifyReport {
            baseline,
            strategy: req.strategy,
            prescreen,
            search_best_rows: search.best_rows,
            search_judgments: search.judgments,
            search_trials: search.trials,
            cache_enabled: req.cache_enabled,
            search_logical_judgments: search_stats.logical_judgments,
            search_cache_hits: search_stats.cache_hits,
            search_process_launches: search_stats.process_launches,
            verdict_hits,
            verdict_misses,
            verdict_unknowns,
            product_path,
            product_digest: rebuilt.output_digest,
            mapping: rebuilt.mapping,
            recheck: None,
            replay_first: None,
            replay_second: None,
            stability: None,
            checkpoint,
            stop_reason: search.stop_reason,
            success: false,
        });
    }

    let mut recheck_trials_cache_bypass = CandidateCache::default();
    let recheck = recheck_rows(&search.best_rows, |remaining| {
        seq += 1;
        recheck_trials_cache_bypass.judge(&scope, remaining, true, || {
            match judge_rows(req, remaining, seq) {
                Ok((verdict, _, _)) => (verdict.kind, 2),
                Err(_) => (CandidateVerdictKind::Unknown, 2),
            }
        })
    });

    let product_path = req.baseline.work_dir.join("final.csv");
    let rebuilt = rebuild_csv_candidate(
        &req.baseline.original_path,
        &product_path,
        &recheck.best_rows,
        &req.baseline.csv_options,
    )
    .map_err(|err| ReduceVerifyError::Failed(err.to_string()))?;

    let replay_first = replay_product(req, &product_path)?;
    let replay_second = replay_product(req, &product_path)?;
    let fields_stable = diff_signature(&req.baseline.project_dir, &replay_first.run_id)?
        == diff_signature(&req.baseline.project_dir, &replay_second.run_id)?;
    let stability = decide_stability(&ReplayObservation {
        first: replay_first.verdict.kind,
        second: replay_second.verdict.kind,
        fields_stable,
    });

    let success = recheck.minimality == MinimalityKind::Confirmed && stability.stable_case_allowed;
    let mut checkpoint = search.checkpoint.clone();
    checkpoint.best_rows = recheck.best_rows.clone();
    checkpoint.fingerprint = rebuilt.output_digest.clone();
    checkpoint.independently_rechecked = true;
    checkpoint.row_minimal = recheck.minimality == MinimalityKind::Confirmed;
    checkpoint.success = success;

    if sha256_file_prefixed(&req.baseline.original_path).map_err(ReduceVerifyError::Failed)?
        != original_digest
    {
        return Err(ReduceVerifyError::Failed(
            "约简核验后原件摘要发生变化".into(),
        ));
    }

    Ok(ReduceVerifyReport {
        baseline,
        strategy: req.strategy,
        prescreen,
        search_best_rows: search.best_rows,
        search_judgments: search.judgments,
        search_trials: search.trials,
        cache_enabled: req.cache_enabled,
        search_logical_judgments: search_stats.logical_judgments,
        search_cache_hits: search_stats.cache_hits,
        search_process_launches: search_stats.process_launches,
        verdict_hits,
        verdict_misses,
        verdict_unknowns,
        product_path,
        product_digest: rebuilt.output_digest,
        mapping: rebuilt.mapping,
        recheck: Some(recheck),
        replay_first: Some(replay_first),
        replay_second: Some(replay_second),
        stability: Some(stability),
        checkpoint,
        stop_reason: ReduceStopReason::SearchFinished,
        success,
    })
}

fn count_verdicts(trials: &[SearchTrial]) -> (u64, u64, u64) {
    let mut hits = 0;
    let mut misses = 0;
    let mut unknowns = 0;
    for trial in trials {
        match trial.verdict {
            CandidateVerdictKind::Hit => hits += 1,
            CandidateVerdictKind::Miss => misses += 1,
            CandidateVerdictKind::Unknown => unknowns += 1,
        }
    }
    (hits, misses, unknowns)
}

fn judge_rows(
    req: &ReduceVerifyRequest,
    rows: &[u64],
    seq: u64,
) -> Result<(CandidateVerdict, String, PathBuf), ReduceVerifyError> {
    let path = req.baseline.work_dir.join(format!("cand-{seq}.csv"));
    rebuild_csv_candidate(
        &req.baseline.original_path,
        &path,
        rows,
        &req.baseline.csv_options,
    )
    .map_err(|err| ReduceVerifyError::Failed(err.to_string()))?;
    let run_id = compare_path(req, &path)?;
    let verdict = judge_run_target(&req.baseline.project_dir, &run_id, &req.baseline.target)
        .map_err(|err| ReduceVerifyError::Failed(err.to_string()))?;
    Ok((verdict, run_id, path))
}

fn replay_product(
    req: &ReduceVerifyRequest,
    product: &Path,
) -> Result<ReplayRun, ReduceVerifyError> {
    let run_id = compare_path(req, product)?;
    let verdict = judge_run_target(&req.baseline.project_dir, &run_id, &req.baseline.target)
        .map_err(|err| ReduceVerifyError::Failed(err.to_string()))?;
    Ok(ReplayRun { run_id, verdict })
}

fn compare_path(req: &ReduceVerifyRequest, input: &Path) -> Result<String, ReduceVerifyError> {
    let result = run_dual_import_compare(&DualImportCompareRequest {
        project_dir: req.baseline.project_dir.clone(),
        input_path: input.to_path_buf(),
        seed_path: req.baseline.seed_path.clone(),
        left_adapter: req.baseline.left_adapter.clone(),
        right_adapter: req.baseline.right_adapter.clone(),
        contract_path: req.baseline.contract_path.clone(),
        profile_id: req.baseline.profile_id.clone(),
        profile_revision: req.baseline.profile_revision,
        baseline_label: "baseline-A".into(),
        candidate_label: "candidate-B".into(),
        request_reduce: false,
        timeout_ms: req.baseline.timeout_ms.min(req.budget.side_timeout_ms),
    })
    .map_err(|err| ReduceVerifyError::Failed(err.summary))?;
    Ok(result.manifest.run_id)
}

fn csv_logical_rows(path: &Path, options: &CsvReadOptions) -> Result<Vec<u64>, ReduceVerifyError> {
    let mut reader = CsvStreamReader::open_path(path, options.clone())
        .map_err(|err| ReduceVerifyError::Failed(err.to_string()))?;
    let mut rows = Vec::new();
    while let Some(row) = reader
        .next_row()
        .map_err(|err| ReduceVerifyError::Failed(err.to_string()))?
    {
        rows.push(row.logical_row);
    }
    Ok(rows)
}

fn compute_prescreened_rows(
    req: &ReduceVerifyRequest,
) -> Result<Option<Vec<u64>>, ReduceVerifyError> {
    let contract_json = if let Some(path) = req.baseline.contract_path.as_deref() {
        fs::read_to_string(path)?
    } else if let (Some(profile_id), Some(revision)) = (
        req.baseline.profile_id.as_deref(),
        req.baseline.profile_revision,
    ) {
        let (store, _) = ProjectStore::open(&req.baseline.project_dir)
            .map_err(|err| ReduceVerifyError::Failed(err.to_string()))?;
        store
            .get_profile_revision(profile_id, revision)
            .map_err(|err| ReduceVerifyError::Failed(err.to_string()))?
            .config_json
    } else {
        return Ok(None);
    };
    let contract: CompareContract = serde_json::from_str(&contract_json)?;
    let compiled = compile_contract(&contract)
        .map_err(|err| ReduceVerifyError::Failed(format!("预筛规则编译失败: {err:?}")))?;
    let indexed = index_csv_input_keys(
        &req.baseline.original_path,
        &compiled,
        &req.baseline.csv_options,
    )
    .map_err(|err| ReduceVerifyError::Failed(err.to_string()))?;
    Ok(Some(select_affected_key_rows(
        &indexed,
        &req.baseline.target,
    )))
}

fn diff_signature(project_dir: &Path, run_id: &str) -> Result<Vec<String>, ReduceVerifyError> {
    let diffs_db = project_dir.join("runs").join(run_id).join("diffs.sqlite");
    if !diffs_db.is_file() {
        return Ok(Vec::new());
    }
    let mut items = DiffStore::open(&diffs_db)
        .map_err(|err| ReduceVerifyError::Failed(err.to_string()))?
        .list_all_diff_items(run_id)
        .map_err(|err| ReduceVerifyError::Failed(err.to_string()))?;
    items.sort_by_key(signature_key);
    Ok(items.iter().map(signature_key).collect())
}

fn signature_key(item: &datarepro_core::diff::DiffItem) -> String {
    format!(
        "{:?}|{}|{}|{}|{}",
        item.kind,
        item.key_token,
        item.field.as_deref().unwrap_or(""),
        item.left_canonical_value.as_deref().unwrap_or(""),
        item.right_canonical_value.as_deref().unwrap_or("")
    )
}
