//! 约简前基线：原件两轮、整表重建与仅表头（D4-05）。

use std::fs;
use std::path::{Path, PathBuf};

use datarepro_core::baseline::{decide_baseline, BaselineDecision, BaselineObservation};
use datarepro_core::candidate_verdict::{CandidateVerdict, CandidateVerdictKind};
use datarepro_core::diff::DiffItem;
use datarepro_core::tabular::CsvReadOptions;
use datarepro_core::target::FrozenTarget;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::adapter_registry::AdapterRef;
use crate::candidate_rebuild::{rebuild_csv_candidate, rebuild_xlsx_candidate};
use crate::candidate_verdict::judge_run_target;
use crate::compare_service::CompareManifest;
use crate::csv_reader::CsvStreamReader;
use crate::diff_store::DiffStore;
use crate::dual_compare::{run_dual_import_compare, DualImportCompareRequest};
use crate::hash::sha256_file_prefixed;
use crate::project_store::ProjectStore;
use crate::xlsx_reader::read_xlsx_rows;

#[derive(Debug, Error)]
pub enum BaselineCheckError {
    #[error("{0}")]
    Failed(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

/// 一次基线检查请求。`reuse_run_id` 仅在同指纹且判定有效时计为原件第一轮。
#[derive(Debug, Clone)]
pub struct BaselineCheckRequest {
    pub project_dir: PathBuf,
    pub original_path: PathBuf,
    pub seed_path: PathBuf,
    pub left_adapter: AdapterRef,
    pub right_adapter: AdapterRef,
    pub contract_path: Option<PathBuf>,
    pub profile_id: Option<String>,
    pub profile_revision: Option<u32>,
    pub target: FrozenTarget,
    pub reuse_run_id: Option<String>,
    pub work_dir: PathBuf,
    pub timeout_ms: u64,
    pub csv_options: CsvReadOptions,
}

/// 基线检查证据。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BaselineCheckReport {
    pub decision: BaselineDecision,
    pub original_digest: String,
    pub reused_run_id: Option<String>,
    pub original_run_ids: Vec<String>,
    pub original_first: CandidateVerdict,
    pub original_second: CandidateVerdict,
    pub original_fields_stable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full_rebuild_path: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full_rebuild_run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full_rebuild: Option<CandidateVerdict>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header_only_path: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header_only_run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header_only: Option<CandidateVerdict>,
}

/// 校验原件两次稳定命中，再判定整表重建和仅表头，最后给出能否搜索。
pub fn run_baseline_check(
    req: &BaselineCheckRequest,
) -> Result<BaselineCheckReport, BaselineCheckError> {
    if !req.original_path.is_file() {
        return Err(BaselineCheckError::Failed(format!(
            "原件不存在: {}",
            req.original_path.display()
        )));
    }
    fs::create_dir_all(&req.work_dir)?;
    let original_digest =
        sha256_file_prefixed(&req.original_path).map_err(BaselineCheckError::Failed)?;

    let mut original_run_ids = Vec::new();
    let mut reused_run_id = None;
    if let Some(run_id) = req.reuse_run_id.as_deref() {
        if reuse_matches(req, run_id, &original_digest)? {
            original_run_ids.push(run_id.to_string());
            reused_run_id = Some(run_id.to_string());
        }
    }
    while original_run_ids.len() < 2 {
        let run_id = compare_input(req, &req.original_path)?;
        original_run_ids.push(run_id);
    }

    let original_first = judge_run_target(&req.project_dir, &original_run_ids[0], &req.target)
        .map_err(|e| BaselineCheckError::Failed(e.to_string()))?;
    let original_second = judge_run_target(&req.project_dir, &original_run_ids[1], &req.target)
        .map_err(|e| BaselineCheckError::Failed(e.to_string()))?;
    let original_fields_stable =
        fields_stable(&req.project_dir, &original_run_ids[0], &original_run_ids[1])?;

    let originals_ready = original_fields_stable
        && original_first.kind == CandidateVerdictKind::Hit
        && original_second.kind == CandidateVerdictKind::Hit;

    let mut full_rebuild_path = None;
    let mut full_rebuild_run_id = None;
    let mut full_rebuild = None;
    let mut header_only_path = None;
    let mut header_only_run_id = None;
    let mut header_only = None;

    if originals_ready {
        let rows = all_logical_rows(&req.original_path, &req.csv_options)?;
        let full_path = candidate_path(&req.work_dir, "full", &req.original_path);
        rebuild_candidate(&req.original_path, &full_path, &rows, &req.csv_options)?;
        let full_run = compare_input(req, &full_path)?;
        let full_verdict = judge_run_target(&req.project_dir, &full_run, &req.target)
            .map_err(|e| BaselineCheckError::Failed(e.to_string()))?;
        full_rebuild_path = Some(full_path);
        full_rebuild_run_id = Some(full_run);
        let full_hit = full_verdict.kind == CandidateVerdictKind::Hit;
        full_rebuild = Some(full_verdict);

        if full_hit {
            let header_path = candidate_path(&req.work_dir, "header_only", &req.original_path);
            rebuild_candidate(&req.original_path, &header_path, &[], &req.csv_options)?;
            let header_run = compare_input(req, &header_path)?;
            let header_verdict = judge_run_target(&req.project_dir, &header_run, &req.target)
                .map_err(|e| BaselineCheckError::Failed(e.to_string()))?;
            header_only_path = Some(header_path);
            header_only_run_id = Some(header_run);
            header_only = Some(header_verdict);
        }
    }

    let after = sha256_file_prefixed(&req.original_path).map_err(BaselineCheckError::Failed)?;
    if after != original_digest {
        return Err(BaselineCheckError::Failed(
            "基线检查过程中原件摘要发生变化".into(),
        ));
    }

    let decision = decide_baseline(&BaselineObservation {
        original_first: &original_first,
        original_second: &original_second,
        original_fields_stable,
        full_rebuild: full_rebuild.as_ref(),
        header_only: header_only.as_ref(),
    });

    Ok(BaselineCheckReport {
        decision,
        original_digest,
        reused_run_id,
        original_run_ids,
        original_first,
        original_second,
        original_fields_stable,
        full_rebuild_path,
        full_rebuild_run_id,
        full_rebuild,
        header_only_path,
        header_only_run_id,
        header_only,
    })
}

fn compare_input(req: &BaselineCheckRequest, input: &Path) -> Result<String, BaselineCheckError> {
    let result = run_dual_import_compare(&DualImportCompareRequest {
        project_dir: req.project_dir.clone(),
        input_path: input.to_path_buf(),
        seed_path: req.seed_path.clone(),
        left_adapter: req.left_adapter.clone(),
        right_adapter: req.right_adapter.clone(),
        contract_path: req.contract_path.clone(),
        profile_id: req.profile_id.clone(),
        profile_revision: req.profile_revision,
        baseline_label: "baseline-A".into(),
        candidate_label: "candidate-B".into(),
        request_reduce: false,
        timeout_ms: req.timeout_ms,
    })
    .map_err(|e| BaselineCheckError::Failed(e.summary))?;
    Ok(result.manifest.run_id)
}

fn reuse_matches(
    req: &BaselineCheckRequest,
    run_id: &str,
    original_digest: &str,
) -> Result<bool, BaselineCheckError> {
    let manifest_path = req
        .project_dir
        .join("runs")
        .join(run_id)
        .join("compare_manifest.json");
    if !manifest_path.is_file() {
        return Ok(false);
    }
    let manifest: CompareManifest = serde_json::from_str(&fs::read_to_string(&manifest_path)?)?;
    let (project, _) = ProjectStore::open(&req.project_dir)
        .map_err(|e| BaselineCheckError::Failed(e.to_string()))?;
    let run = project
        .get_frozen_run(run_id)
        .map_err(|e| BaselineCheckError::Failed(e.to_string()))?;
    if run.input_ids.len() != 1 {
        return Ok(false);
    }
    let input = project
        .get_input(&run.input_ids[0])
        .map_err(|e| BaselineCheckError::Failed(e.to_string()))?;
    let seed = run.seed_digest.unwrap_or_else(|| "none".into());
    if input.digest != original_digest
        || seed != req.target.binding.seed_digest
        || manifest.profile_digest != req.target.binding.profile_digest
    {
        return Ok(false);
    }
    let verdict = judge_run_target(&req.project_dir, run_id, &req.target)
        .map_err(|e| BaselineCheckError::Failed(e.to_string()))?;
    Ok(verdict.kind == CandidateVerdictKind::Hit)
}

fn fields_stable(
    project_dir: &Path,
    left_run: &str,
    right_run: &str,
) -> Result<bool, BaselineCheckError> {
    Ok(diff_signature(project_dir, left_run)? == diff_signature(project_dir, right_run)?)
}

fn diff_signature(project_dir: &Path, run_id: &str) -> Result<Vec<String>, BaselineCheckError> {
    let diffs_db = project_dir.join("runs").join(run_id).join("diffs.sqlite");
    if !diffs_db.is_file() {
        return Ok(Vec::new());
    }
    let mut items = DiffStore::open(&diffs_db)
        .map_err(|e| BaselineCheckError::Failed(e.to_string()))?
        .list_all_diff_items(run_id)
        .map_err(|e| BaselineCheckError::Failed(e.to_string()))?;
    items.sort_by_key(signature_key);
    Ok(items.iter().map(signature_key).collect())
}

fn signature_key(item: &DiffItem) -> String {
    format!(
        "{:?}|{}|{}|{}|{}",
        item.kind,
        item.key_token,
        item.field.as_deref().unwrap_or(""),
        item.left_canonical_value.as_deref().unwrap_or(""),
        item.right_canonical_value.as_deref().unwrap_or("")
    )
}

fn all_logical_rows(path: &Path, options: &CsvReadOptions) -> Result<Vec<u64>, BaselineCheckError> {
    if is_xlsx(path) {
        let table =
            read_xlsx_rows(path, None).map_err(|e| BaselineCheckError::Failed(e.to_string()))?;
        return Ok(table.rows.into_iter().map(|row| row.logical_row).collect());
    }
    let mut reader = CsvStreamReader::open_path(path, options.clone())
        .map_err(|e| BaselineCheckError::Failed(e.to_string()))?;
    let mut rows = Vec::new();
    while let Some(row) = reader
        .next_row()
        .map_err(|e| BaselineCheckError::Failed(e.to_string()))?
    {
        rows.push(row.logical_row);
    }
    Ok(rows)
}

fn rebuild_candidate(
    original: &Path,
    output: &Path,
    rows: &[u64],
    options: &CsvReadOptions,
) -> Result<(), BaselineCheckError> {
    if is_xlsx(original) {
        rebuild_xlsx_candidate(original, output, rows)
            .map_err(|e| BaselineCheckError::Failed(e.to_string()))?;
    } else {
        rebuild_csv_candidate(original, output, rows, options)
            .map_err(|e| BaselineCheckError::Failed(e.to_string()))?;
    }
    Ok(())
}

fn candidate_path(work_dir: &Path, label: &str, original: &Path) -> PathBuf {
    let ext = if is_xlsx(original) { "xlsx" } else { "csv" };
    work_dir.join(format!("{label}.{ext}"))
}

fn is_xlsx(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("xlsx"))
}
