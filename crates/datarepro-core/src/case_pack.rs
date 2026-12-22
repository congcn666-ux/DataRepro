//! 可迁移本地案例包清单（D5-02）。
//!
//! 清单只保存相对路径、摘要和适配器别名。命令、凭据和机器绝对路径一律拒绝。

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::case_expect::{CaseBinding, CaseExpectationDraft, PositiveExpectation};
use crate::target::FrozenTarget;
use crate::CASE_PROTOCOL_VERSION;

/// 案例包中的适配器别名绑定。不含本机可执行路径。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaseAdapterAlias {
    pub alias: String,
    pub fingerprint: String,
}

/// 版本化案例包清单。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CasePackManifest {
    pub protocol: u32,
    pub case_id: String,
    pub sample_ref: String,
    pub expected_ref: String,
    pub contract_ref: String,
    pub seed_ref: String,
    pub sample_digest: String,
    pub expected_digest: String,
    pub contract_digest: String,
    pub seed_digest: String,
    pub profile_digest: String,
    pub left_adapter: CaseAdapterAlias,
    pub right_adapter: CaseAdapterAlias,
    pub requires_original: bool,
    pub positives: Vec<PositiveExpectation>,
    pub forbidden: FrozenTarget,
}

/// 案例包内保存的正向预期与禁止复发目标。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CasePackExpectation {
    pub protocol: u32,
    pub binding: CaseBinding,
    pub positives: Vec<PositiveExpectation>,
    pub forbidden: FrozenTarget,
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum CasePackError {
    #[error("未知案例协议主版本 {0}")]
    UnknownProtocol(u32),
    #[error("案例标识不能为空")]
    EmptyCaseId,
    #[error("清单字段 `{field}` 不能携带绝对路径: {value}")]
    AbsolutePath { field: String, value: String },
    #[error("清单字段 `{field}` 不能携带命令或凭据: {value}")]
    ForbiddenContent { field: String, value: String },
    #[error("适配器别名不能为空")]
    EmptyAlias,
    #[error("只有正式案例才能封装")]
    NotFormal,
}

/// 从正式预期草稿生成清单骨架。摘要由打包层填入。
pub fn manifest_from_formal_draft(
    case_id: &str,
    draft: &CaseExpectationDraft,
    left_alias: &str,
    right_alias: &str,
) -> Result<CasePackManifest, CasePackError> {
    if draft.kind != crate::case_expect::CaseDraftKind::Formal {
        return Err(CasePackError::NotFormal);
    }
    let manifest = CasePackManifest {
        protocol: CASE_PROTOCOL_VERSION,
        case_id: case_id.to_string(),
        sample_ref: "sample.csv".into(),
        expected_ref: "expected.json".into(),
        contract_ref: "contract.json".into(),
        seed_ref: "seed.dat".into(),
        sample_digest: draft.binding.sample_digest.clone(),
        expected_digest: String::new(),
        contract_digest: draft.binding.profile_digest.clone(),
        seed_digest: draft.binding.seed_digest.clone(),
        profile_digest: draft.binding.profile_digest.clone(),
        left_adapter: CaseAdapterAlias {
            alias: left_alias.to_string(),
            fingerprint: draft.binding.left_build.clone(),
        },
        right_adapter: CaseAdapterAlias {
            alias: right_alias.to_string(),
            fingerprint: draft.binding.right_build.clone(),
        },
        requires_original: false,
        positives: draft.positives.clone(),
        forbidden: draft.forbidden.clone(),
    };
    validate_case_pack_manifest(&manifest)?;
    Ok(manifest)
}

/// 校验清单可迁移：协议已知，路径相对，不含命令、凭据或绝对路径。
pub fn validate_case_pack_manifest(manifest: &CasePackManifest) -> Result<(), CasePackError> {
    if manifest.protocol != CASE_PROTOCOL_VERSION {
        return Err(CasePackError::UnknownProtocol(manifest.protocol));
    }
    if manifest.case_id.trim().is_empty() {
        return Err(CasePackError::EmptyCaseId);
    }
    if manifest.left_adapter.alias.trim().is_empty()
        || manifest.right_adapter.alias.trim().is_empty()
    {
        return Err(CasePackError::EmptyAlias);
    }
    for (field, value) in [
        ("sample_ref", manifest.sample_ref.as_str()),
        ("expected_ref", manifest.expected_ref.as_str()),
        ("contract_ref", manifest.contract_ref.as_str()),
        ("seed_ref", manifest.seed_ref.as_str()),
        ("left_adapter.alias", manifest.left_adapter.alias.as_str()),
        ("right_adapter.alias", manifest.right_adapter.alias.as_str()),
        ("case_id", manifest.case_id.as_str()),
    ] {
        reject_unsafe_text(field, value)?;
        if field.ends_with("_ref") {
            reject_non_relative_ref(field, value)?;
        }
    }
    Ok(())
}

/// 读取后按重绑别名核对入口。别名变化不影响样本与规则摘要。
pub fn rebind_case_aliases(
    manifest: &CasePackManifest,
    left_alias: &str,
    right_alias: &str,
) -> Result<CasePackManifest, CasePackError> {
    let mut rebound = manifest.clone();
    rebound.left_adapter.alias = left_alias.to_string();
    rebound.right_adapter.alias = right_alias.to_string();
    validate_case_pack_manifest(&rebound)?;
    Ok(rebound)
}

fn reject_non_relative_ref(field: &str, value: &str) -> Result<(), CasePackError> {
    if value.trim().is_empty()
        || value.contains("..")
        || value.starts_with('/')
        || value.starts_with('\\')
        || value.contains(':')
    {
        return Err(CasePackError::AbsolutePath {
            field: field.into(),
            value: value.into(),
        });
    }
    Ok(())
}

fn reject_unsafe_text(field: &str, value: &str) -> Result<(), CasePackError> {
    let lowered = value.to_ascii_lowercase();
    if looks_absolute(value)
        || lowered.contains("password")
        || lowered.contains("secret")
        || lowered.contains("token=")
        || lowered.contains("cmd.exe")
        || lowered.contains("powershell")
        || lowered.contains("/bin/")
        || value.contains("&&")
        || value.contains('|')
    {
        if looks_absolute(value) {
            return Err(CasePackError::AbsolutePath {
                field: field.into(),
                value: value.into(),
            });
        }
        return Err(CasePackError::ForbiddenContent {
            field: field.into(),
            value: value.into(),
        });
    }
    Ok(())
}

fn looks_absolute(value: &str) -> bool {
    let trimmed = value.trim();
    trimmed.starts_with('/')
        || trimmed.starts_with('\\')
        || trimmed.starts_with("\\\\")
        || (trimmed.len() >= 3
            && trimmed.as_bytes()[1] == b':'
            && (trimmed.as_bytes()[2] == b'\\' || trimmed.as_bytes()[2] == b'/'))
}
