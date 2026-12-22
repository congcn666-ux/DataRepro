use datarepro_core::baseline::{decide_baseline, BaselineDecisionKind, BaselineObservation};
use datarepro_core::candidate_verdict::{CandidateVerdict, CandidateVerdictKind};

fn verdict(kind: CandidateVerdictKind, reason: &str) -> CandidateVerdict {
    CandidateVerdict {
        kind,
        reason: reason.into(),
    }
}

fn hit() -> CandidateVerdict {
    verdict(CandidateVerdictKind::Hit, "命中")
}

fn miss() -> CandidateVerdict {
    verdict(CandidateVerdictKind::Miss, "未命中")
}

fn unknown() -> CandidateVerdict {
    verdict(CandidateVerdictKind::Unknown, "超时")
}

#[test]
fn stable_original_full_hit_header_miss_allows_search() {
    let first = hit();
    let second = hit();
    let full = hit();
    let header = miss();
    let decision = decide_baseline(&BaselineObservation {
        original_first: &first,
        original_second: &second,
        original_fields_stable: true,
        full_rebuild: Some(&full),
        header_only: Some(&header),
    });
    assert_eq!(decision.kind, BaselineDecisionKind::AllowSearch);
    assert!(decision.search_allowed);
    assert!(!decision.enter_recheck);
}

#[test]
fn header_only_hit_returns_zero_rows_and_enters_recheck() {
    let first = hit();
    let second = hit();
    let full = hit();
    let header = hit();
    let decision = decide_baseline(&BaselineObservation {
        original_first: &first,
        original_second: &second,
        original_fields_stable: true,
        full_rebuild: Some(&full),
        header_only: Some(&header),
    });
    assert_eq!(decision.kind, BaselineDecisionKind::HeaderOnlyRecheck);
    assert!(!decision.search_allowed);
    assert!(decision.enter_recheck);
    assert_eq!(decision.remaining_data_rows, Some(0));
    assert!(decision.reason.contains("零数据行"));
}

#[test]
fn full_rebuild_miss_stops_for_possible_format_dependence() {
    let first = hit();
    let second = hit();
    let full = miss();
    let decision = decide_baseline(&BaselineObservation {
        original_first: &first,
        original_second: &second,
        original_fields_stable: true,
        full_rebuild: Some(&full),
        header_only: None,
    });
    assert_eq!(decision.kind, BaselineDecisionKind::StopFormatDependence);
    assert!(!decision.search_allowed);
    assert!(decision.reason.contains("格式"));
}

#[test]
fn original_drift_or_unknown_does_not_start_search() {
    let first = hit();
    let second = miss();
    let drifted = decide_baseline(&BaselineObservation {
        original_first: &first,
        original_second: &second,
        original_fields_stable: true,
        full_rebuild: None,
        header_only: None,
    });
    assert_eq!(drifted.kind, BaselineDecisionKind::StopDrift);
    assert!(!drifted.search_allowed);

    let unstable_fields = decide_baseline(&BaselineObservation {
        original_first: &first,
        original_second: &first,
        original_fields_stable: false,
        full_rebuild: None,
        header_only: None,
    });
    assert_eq!(unstable_fields.kind, BaselineDecisionKind::StopDrift);

    let timed = unknown();
    let unknown_round = decide_baseline(&BaselineObservation {
        original_first: &first,
        original_second: &timed,
        original_fields_stable: true,
        full_rebuild: None,
        header_only: None,
    });
    assert_eq!(unknown_round.kind, BaselineDecisionKind::StopUnknown);
    assert!(!unknown_round.search_allowed);
}
