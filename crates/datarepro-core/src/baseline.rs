//! 约简前基线判定（D4-05，覆盖 F10-T04）。
//!
//! 原件须两次稳定命中。整表重建丢失目标则停止并提示可能依赖格式。
//! 仅表头仍命中时返回零数据行并进入复验。漂移或未知不得开始搜索。

use serde::{Deserialize, Serialize};

use crate::candidate_verdict::{CandidateVerdict, CandidateVerdictKind};

/// 基线检查结论。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BaselineDecisionKind {
    AllowSearch,
    HeaderOnlyRecheck,
    StopFormatDependence,
    StopDrift,
    StopOriginalMiss,
    StopUnknown,
}

/// 带原因的基线结论。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BaselineDecision {
    pub kind: BaselineDecisionKind,
    pub search_allowed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remaining_data_rows: Option<u64>,
    pub enter_recheck: bool,
    pub reason: String,
}

/// 一次基线观察。整表或空表尚未执行时对应字段为空。
#[derive(Debug, Clone, Copy)]
pub struct BaselineObservation<'a> {
    pub original_first: &'a CandidateVerdict,
    pub original_second: &'a CandidateVerdict,
    pub original_fields_stable: bool,
    pub full_rebuild: Option<&'a CandidateVerdict>,
    pub header_only: Option<&'a CandidateVerdict>,
}

/// 按原件、整表重建、仅表头的顺序决定能否搜索。
pub fn decide_baseline(observation: &BaselineObservation<'_>) -> BaselineDecision {
    if is_unknown(observation.original_first) || is_unknown(observation.original_second) {
        return stop(
            BaselineDecisionKind::StopUnknown,
            unknown_reason(
                "原件",
                observation.original_first,
                observation.original_second,
            ),
        );
    }
    if !observation.original_fields_stable
        || observation.original_first.kind != observation.original_second.kind
    {
        return stop(
            BaselineDecisionKind::StopDrift,
            "原件两轮结果漂移，不开始搜索",
        );
    }
    if observation.original_first.kind != CandidateVerdictKind::Hit {
        return stop(
            BaselineDecisionKind::StopOriginalMiss,
            "原件未能两次稳定命中冻结目标，不开始搜索",
        );
    }

    let Some(full) = observation.full_rebuild else {
        return stop(
            BaselineDecisionKind::StopUnknown,
            "整表重建尚未判定，不开始搜索",
        );
    };
    if is_unknown(full) {
        return stop(
            BaselineDecisionKind::StopUnknown,
            format!("整表重建结论未知，不开始搜索: {}", full.reason),
        );
    }
    if full.kind != CandidateVerdictKind::Hit {
        return stop(
            BaselineDecisionKind::StopFormatDependence,
            "整表重建丢失目标，可能依赖原件格式，已停止并保留原件",
        );
    }

    let Some(header) = observation.header_only else {
        return stop(
            BaselineDecisionKind::StopUnknown,
            "仅表头候选尚未判定，不开始搜索",
        );
    };
    if is_unknown(header) {
        return stop(
            BaselineDecisionKind::StopUnknown,
            format!("仅表头结论未知，不开始搜索: {}", header.reason),
        );
    }
    if header.kind == CandidateVerdictKind::Hit {
        return BaselineDecision {
            kind: BaselineDecisionKind::HeaderOnlyRecheck,
            search_allowed: false,
            remaining_data_rows: Some(0),
            enter_recheck: true,
            reason: "仅表头仍命中冻结目标，返回零数据行并进入复验；输入数据可能与目标无关".into(),
        };
    }

    BaselineDecision {
        kind: BaselineDecisionKind::AllowSearch,
        search_allowed: true,
        remaining_data_rows: None,
        enter_recheck: false,
        reason: "原件两次稳定命中，整表重建仍命中，仅表头未命中，允许搜索".into(),
    }
}

fn is_unknown(verdict: &CandidateVerdict) -> bool {
    verdict.kind == CandidateVerdictKind::Unknown
}

fn unknown_reason(label: &str, first: &CandidateVerdict, second: &CandidateVerdict) -> String {
    if is_unknown(first) {
        format!("{label}第一轮结论未知，不开始搜索: {}", first.reason)
    } else {
        format!("{label}第二轮结论未知，不开始搜索: {}", second.reason)
    }
}

fn stop(kind: BaselineDecisionKind, reason: impl Into<String>) -> BaselineDecision {
    BaselineDecision {
        kind,
        search_allowed: false,
        remaining_data_rows: None,
        enter_recheck: false,
        reason: reason.into(),
    }
}
