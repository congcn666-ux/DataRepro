//! 写出和重读可迁移本地案例包（D5-02）。
//!
//! 包内只保留相对路径、摘要和适配器别名。来源映射写到包外本地目录。

use std::fs;
use std::path::{Path, PathBuf};

use datarepro_core::case_expect::CaseExpectationDraft;
use datarepro_core::case_pack::{
    manifest_from_formal_draft, rebind_case_aliases, validate_case_pack_manifest,
    CasePackExpectation, CasePackManifest,
};
use thiserror::Error;

use crate::hash::sha256_file_prefixed;

const MANIFEST_NAME: &str = "manifest.json";

#[derive(Debug, Error)]
pub enum CasePackStoreError {
    #[error("{0}")]
    Failed(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

/// 写出案例包的请求。
#[derive(Debug, Clone)]
pub struct WriteCasePackRequest {
    pub pack_dir: PathBuf,
    pub origin_map_dir: PathBuf,
    pub origin_map_path: Option<PathBuf>,
    pub case_id: String,
    pub draft: CaseExpectationDraft,
    pub sample_path: PathBuf,
    pub contract_path: PathBuf,
    pub seed_path: PathBuf,
    pub left_alias: String,
    pub right_alias: String,
}

/// 重读后的案例包。路径均解析到当前包目录。
#[derive(Debug, Clone)]
pub struct LoadedCasePack {
    pub pack_dir: PathBuf,
    pub manifest: CasePackManifest,
    pub sample_path: PathBuf,
    pub expected_path: PathBuf,
    pub contract_path: PathBuf,
    pub seed_path: PathBuf,
}

/// 写出可迁移案例包。来源映射留在 `origin_map_dir`，不进入包内。
pub fn write_case_pack(req: &WriteCasePackRequest) -> Result<CasePackManifest, CasePackStoreError> {
    if req.pack_dir.exists() {
        return Err(fail(format!(
            "案例包目录已存在，拒绝覆盖: {}",
            req.pack_dir.display()
        )));
    }
    for path in [&req.sample_path, &req.contract_path, &req.seed_path] {
        if !path.is_file() {
            return Err(fail(format!("案例附件不存在: {}", path.display())));
        }
    }

    fs::create_dir_all(&req.pack_dir)?;
    fs::create_dir_all(&req.origin_map_dir)?;
    fs::copy(&req.sample_path, req.pack_dir.join("sample.csv"))?;
    fs::copy(&req.contract_path, req.pack_dir.join("contract.json"))?;
    fs::copy(&req.seed_path, req.pack_dir.join("seed.dat"))?;

    let expected = CasePackExpectation {
        protocol: req.draft.protocol,
        binding: req.draft.binding.clone(),
        positives: req.draft.positives.clone(),
        forbidden: req.draft.forbidden.clone(),
    };
    let expected_path = req.pack_dir.join("expected.json");
    fs::write(&expected_path, serde_json::to_vec_pretty(&expected)?)?;

    if let Some(origin) = &req.origin_map_path {
        if origin.is_file() {
            fs::copy(
                origin,
                req.origin_map_dir
                    .join(format!("{}.origin-map.json", req.case_id)),
            )?;
        }
    }

    let mut manifest =
        manifest_from_formal_draft(&req.case_id, &req.draft, &req.left_alias, &req.right_alias)
            .map_err(|err| fail(err.to_string()))?;
    manifest.sample_digest = digest(&req.pack_dir.join("sample.csv"))?;
    manifest.expected_digest = digest(&expected_path)?;
    manifest.contract_digest = digest(&req.pack_dir.join("contract.json"))?;
    manifest.seed_digest = digest(&req.pack_dir.join("seed.dat"))?;
    validate_case_pack_manifest(&manifest).map_err(|err| fail(err.to_string()))?;
    reject_pack_leaks(&req.pack_dir)?;
    fs::write(
        req.pack_dir.join(MANIFEST_NAME),
        serde_json::to_vec_pretty(&manifest)?,
    )?;
    Ok(manifest)
}

/// 重读案例包。可重绑别名。改单元格、缺附件或未知主版本时拒绝启动。
pub fn load_case_pack(
    pack_dir: &Path,
    left_alias: Option<&str>,
    right_alias: Option<&str>,
) -> Result<LoadedCasePack, CasePackStoreError> {
    let manifest_path = pack_dir.join(MANIFEST_NAME);
    if !manifest_path.is_file() {
        return Err(fail("案例包缺少 manifest.json"));
    }
    let manifest: CasePackManifest = serde_json::from_slice(&fs::read(&manifest_path)?)?;
    validate_case_pack_manifest(&manifest).map_err(|err| fail(err.to_string()))?;
    let manifest = match (left_alias, right_alias) {
        (Some(left), Some(right)) => {
            rebind_case_aliases(&manifest, left, right).map_err(|err| fail(err.to_string()))?
        }
        (None, None) => manifest,
        _ => return Err(fail("重绑适配器别名必须同时提供左右两侧")),
    };

    let sample_path = resolve_ref(pack_dir, &manifest.sample_ref)?;
    let expected_path = resolve_ref(pack_dir, &manifest.expected_ref)?;
    let contract_path = resolve_ref(pack_dir, &manifest.contract_ref)?;
    let seed_path = resolve_ref(pack_dir, &manifest.seed_ref)?;
    for path in [&sample_path, &expected_path, &contract_path, &seed_path] {
        if !path.is_file() {
            return Err(fail(format!("案例附件缺失: {}", path.display())));
        }
    }
    expect_digest(&sample_path, &manifest.sample_digest, "样本")?;
    expect_digest(&expected_path, &manifest.expected_digest, "期望")?;
    expect_digest(&contract_path, &manifest.contract_digest, "规则")?;
    expect_digest(&seed_path, &manifest.seed_digest, "种子")?;
    reject_pack_leaks(pack_dir)?;

    Ok(LoadedCasePack {
        pack_dir: pack_dir.to_path_buf(),
        manifest,
        sample_path,
        expected_path,
        contract_path,
        seed_path,
    })
}

fn resolve_ref(pack_dir: &Path, relative: &str) -> Result<PathBuf, CasePackStoreError> {
    if relative.contains("..") || Path::new(relative).is_absolute() {
        return Err(fail(format!("案例引用必须是包内相对路径: {relative}")));
    }
    Ok(pack_dir.join(relative))
}

fn expect_digest(path: &Path, expected: &str, label: &str) -> Result<(), CasePackStoreError> {
    let actual = digest(path)?;
    if actual != expected {
        return Err(fail(format!(
            "{label}摘要不匹配，拒绝启动: 期望 {expected} 实际 {actual}"
        )));
    }
    Ok(())
}

fn digest(path: &Path) -> Result<String, CasePackStoreError> {
    sha256_file_prefixed(path).map_err(CasePackStoreError::Failed)
}

fn reject_pack_leaks(pack_dir: &Path) -> Result<(), CasePackStoreError> {
    for entry in fs::read_dir(pack_dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().to_string();
        if name.ends_with(".origin-map.json") {
            return Err(fail("来源映射必须留在本地，不能进入可迁移案例包"));
        }
        if entry.path().is_file() {
            let text = fs::read_to_string(entry.path()).unwrap_or_default();
            if looks_like_abs_or_secret(&text) {
                return Err(fail(format!("案例包文件 `{name}` 含绝对路径、命令或凭据")));
            }
        }
    }
    Ok(())
}

fn looks_like_abs_or_secret(text: &str) -> bool {
    let lowered = text.to_ascii_lowercase();
    lowered.contains("password")
        || lowered.contains("cmd.exe")
        || text.contains(":\\")
        || text.contains(":/")
}

fn fail(summary: impl Into<String>) -> CasePackStoreError {
    CasePackStoreError::Failed(summary.into())
}
