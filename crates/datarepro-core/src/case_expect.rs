//! 固化正向预期和禁止复发条件（D5-01）。
//!
//! 只接收独立复验稳定的样本。正向预期保存正确业务结果，禁止复发条件保存原差异目标。
//! 基准违反必需规则时不能自动当作答案。未复验或冲突时只保留调查材料。

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::target::FrozenTarget;
use crate::CASE_PROTOCOL_VERSION;

/// 一条正向预期。S1 至少包含两条独立货号及其正确数量。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PositiveExpectation {
    pub sku: String,
    pub qty: i64,
}

/// 业务确认记录。未确认时不能把基准自动写成答案。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BaselineConfirmation {
    pub confirmed: bool,
    pub note: String,
}

/// 样本独立复验状态。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaseSampleStatus {
    pub independently_rechecked: bool,
    pub stable: bool,
    pub sample_digest: String,
}

/// 案例绑定的样本、规则、种子和两版构建。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaseBinding {
    pub sample_digest: String,
    pub profile_digest: String,
    pub seed_digest: String,
    pub left_build: String,
    pub right_build: String,
}

/// 正式案例或调查材料。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaseDraftKind {
    Formal,
    Investigation,
}

/// 冻结后的案例预期草稿。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaseExpectationDraft {
    pub protocol: u32,
    pub kind: CaseDraftKind,
    pub binding: CaseBinding,
    pub positives: Vec<PositiveExpectation>,
    pub forbidden: FrozenTarget,
    pub confirmation: BaselineConfirmation,
    pub baseline_rule_failures: Vec<String>,
    pub reason: String,
}

/// 冻结请求。
#[derive(Debug, Clone)]
pub struct CaseExpectationRequest {
    pub sample: CaseSampleStatus,
    pub binding: CaseBinding,
    pub positives: Vec<PositiveExpectation>,
    pub forbidden: FrozenTarget,
    pub confirmation: BaselineConfirmation,
    pub baseline_rule_failures: Vec<String>,
    pub required_skus: Vec<String>,
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum CaseExpectationError {
    #[error("样本摘要与绑定不一致")]
    DigestMismatch,
    #[error("禁止复发目标不能为空")]
    EmptyForbidden,
    #[error("正向预期货号不能为空")]
    EmptySku,
}

/// 冻结正向预期。不满足正式条件时返回调查材料，不丢弃已收集证据。
pub fn freeze_case_expectation(
    req: &CaseExpectationRequest,
) -> Result<CaseExpectationDraft, CaseExpectationError> {
    if req.sample.sample_digest != req.binding.sample_digest {
        return Err(CaseExpectationError::DigestMismatch);
    }
    if req.forbidden.conditions.is_empty() {
        return Err(CaseExpectationError::EmptyForbidden);
    }
    if req.positives.iter().any(|item| item.sku.trim().is_empty()) {
        return Err(CaseExpectationError::EmptySku);
    }

    let mut reasons = Vec::new();
    if !req.sample.independently_rechecked {
        reasons.push("样本尚未独立复验".to_string());
    }
    if !req.sample.stable {
        reasons.push("样本复现不稳定".to_string());
    }
    if !req.confirmation.confirmed {
        reasons.push("基准尚未经业务确认".to_string());
    }
    if !req.baseline_rule_failures.is_empty() {
        reasons.push("基准违反必需规则，不能自动当作答案".to_string());
    }
    if let Some(conflict) = positive_conflict(&req.positives, &req.required_skus) {
        reasons.push(conflict);
    }

    let kind = if reasons.is_empty() {
        CaseDraftKind::Formal
    } else {
        CaseDraftKind::Investigation
    };
    let reason = if reasons.is_empty() {
        "独立复验稳定且正向预期已确认".into()
    } else {
        reasons.join("；")
    };

    Ok(CaseExpectationDraft {
        protocol: CASE_PROTOCOL_VERSION,
        kind,
        binding: req.binding.clone(),
        positives: req.positives.clone(),
        forbidden: req.forbidden.clone(),
        confirmation: req.confirmation.clone(),
        baseline_rule_failures: req.baseline_rule_failures.clone(),
        reason,
    })
}

fn positive_conflict(positives: &[PositiveExpectation], required: &[String]) -> Option<String> {
    let mut seen = BTreeSet::new();
    for item in positives {
        if !seen.insert(item.sku.clone()) {
            return Some(format!("正向预期货号 `{}` 冲突重复", item.sku));
        }
    }
    for sku in required {
        if !positives.iter().any(|item| item.sku == *sku) {
            return Some(format!("正向预期缺少独立货号 `{sku}`"));
        }
    }
    None
}
