//! 把冻结目标写入运行目录，并按当前差异与绑定复判。

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use datarepro_core::target::{
    evaluate_target, freeze_target, FrozenTarget, TargetBinding, TargetError, TargetVerdict,
};
use thiserror::Error;

use crate::compare_service::CompareManifest;
use crate::diff_store::DiffStore;
use crate::project_store::ProjectStore;

#[derive(Debug, Error)]
pub enum TargetStoreError {
    #[error("{0}")]
    Target(#[from] TargetError),
    #[error("运行尚未完成比较，不能冻结目标")]
    RunNotReady,
    #[error("差异项 `{0}` 不存在")]
    DiffNotFound(String),
    #[error("尚未冻结目标")]
    TargetMissing,
    #[error("{0}")]
    Store(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

pub fn target_path(project_dir: &Path, run_id: &str) -> PathBuf {
    project_dir.join("runs").join(run_id).join("target.json")
}

pub fn freeze_run_target(
    project_dir: &Path,
    run_id: &str,
    diff_ids: &[String],
) -> Result<FrozenTarget, TargetStoreError> {
    let (manifest, diffs, binding) = load_run_context(project_dir, run_id)?;
    let mut selected = Vec::with_capacity(diff_ids.len());
    for id in diff_ids {
        let item = diffs
            .iter()
            .find(|item| item.diff_id == *id)
            .cloned()
            .ok_or_else(|| TargetStoreError::DiffNotFound(id.clone()))?;
        selected.push(item);
    }
    let ignored: Vec<String> = manifest.declared_scope.ignored_fields.clone();
    let target = freeze_target(&selected, &ignored, binding)?;
    write_target_atomic(&target_path(project_dir, run_id), &target)?;
    Ok(target)
}

pub fn load_run_target(project_dir: &Path, run_id: &str) -> Result<FrozenTarget, TargetStoreError> {
    let path = target_path(project_dir, run_id);
    if !path.is_file() {
        return Err(TargetStoreError::TargetMissing);
    }
    Ok(serde_json::from_str(&fs::read_to_string(path)?)?)
}

pub fn evaluate_run_target(
    project_dir: &Path,
    run_id: &str,
) -> Result<TargetVerdict, TargetStoreError> {
    let target = load_run_target(project_dir, run_id)?;
    let (_, diffs, binding) = load_run_context(project_dir, run_id)?;
    Ok(evaluate_target(&target, &diffs, &binding)?)
}

pub fn evaluate_target_against_diffs(
    target: &FrozenTarget,
    diffs: &[datarepro_core::diff::DiffItem],
    binding: &TargetBinding,
) -> Result<TargetVerdict, TargetStoreError> {
    Ok(evaluate_target(target, diffs, binding)?)
}

fn load_run_context(
    project_dir: &Path,
    run_id: &str,
) -> Result<
    (
        CompareManifest,
        Vec<datarepro_core::diff::DiffItem>,
        TargetBinding,
    ),
    TargetStoreError,
> {
    let manifest_path = project_dir
        .join("runs")
        .join(run_id)
        .join("compare_manifest.json");
    if !manifest_path.is_file() {
        return Err(TargetStoreError::RunNotReady);
    }
    let manifest: CompareManifest = serde_json::from_str(&fs::read_to_string(&manifest_path)?)?;
    if manifest.summary.is_none() {
        return Err(TargetStoreError::RunNotReady);
    }
    let diffs_db = project_dir.join("runs").join(run_id).join("diffs.sqlite");
    let store = DiffStore::open(&diffs_db).map_err(|e| TargetStoreError::Store(e.to_string()))?;
    let diffs = store
        .list_all_diff_items(run_id)
        .map_err(|e| TargetStoreError::Store(e.to_string()))?;
    let (project, _) =
        ProjectStore::open(project_dir).map_err(|e| TargetStoreError::Store(e.to_string()))?;
    let run = project
        .get_frozen_run(run_id)
        .map_err(|e| TargetStoreError::Store(e.to_string()))?;
    let binding = TargetBinding {
        profile_digest: manifest.profile_digest.clone(),
        seed_digest: run.seed_digest.unwrap_or_else(|| "none".into()),
    };
    Ok((manifest, diffs, binding))
}

fn write_target_atomic(path: &Path, target: &FrozenTarget) -> Result<(), TargetStoreError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    {
        let mut file = File::create(&tmp)?;
        file.write_all(&serde_json::to_vec_pretty(target)?)?;
        file.sync_all()?;
    }
    fs::rename(&tmp, path)?;
    Ok(())
}
