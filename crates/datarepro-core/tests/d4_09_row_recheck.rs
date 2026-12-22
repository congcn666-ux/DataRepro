use datarepro_core::candidate_verdict::CandidateVerdictKind;
use datarepro_core::row_recheck::{
    decide_stability, recheck_rows, MinimalityKind, ReplayObservation, StabilityKind,
};

fn hits_if_contains(required: &'static [u64]) -> impl FnMut(&[u64]) -> CandidateVerdictKind {
    move |rows| {
        if required.iter().all(|row| rows.contains(row)) {
            CandidateVerdictKind::Hit
        } else {
            CandidateVerdictKind::Miss
        }
    }
}

#[test]
fn extra_row_is_dropped_and_recheck_restarts() {
    let result = recheck_rows(&[2, 5, 9], hits_if_contains(&[2, 5]));
    assert_eq!(result.best_rows, vec![2, 5]);
    assert_eq!(result.minimality, MinimalityKind::Confirmed);
    assert!(result
        .trials
        .iter()
        .any(|trial| trial.accepted && trial.removed_row == 9));
    let last_pass: Vec<_> = result.trials.iter().rev().take(2).collect();
    assert!(last_pass
        .iter()
        .all(|trial| trial.verdict == CandidateVerdictKind::Miss));
}

#[test]
fn already_minimal_pair_cannot_drop_either_row() {
    let result = recheck_rows(&[44, 799], hits_if_contains(&[44, 799]));
    assert_eq!(result.best_rows, vec![44, 799]);
    assert_eq!(result.minimality, MinimalityKind::Confirmed);
    assert_eq!(result.trials.len(), 2);
    assert!(result
        .trials
        .iter()
        .all(|trial| trial.verdict == CandidateVerdictKind::Miss && !trial.accepted));
}

#[test]
fn unknown_single_delete_cannot_claim_minimal() {
    let result = recheck_rows(&[44, 799], |rows| {
        if rows == [799] {
            CandidateVerdictKind::Unknown
        } else if rows.contains(&44) && rows.contains(&799) {
            CandidateVerdictKind::Hit
        } else {
            CandidateVerdictKind::Miss
        }
    });
    assert_eq!(result.best_rows, vec![44, 799]);
    assert_eq!(result.minimality, MinimalityKind::Unconfirmed);
    assert!(result.reason.contains("未知"));
}

#[test]
fn drift_or_unknown_replay_cannot_issue_stable_case() {
    let drift = decide_stability(&ReplayObservation {
        first: CandidateVerdictKind::Hit,
        second: CandidateVerdictKind::Miss,
        fields_stable: false,
    });
    assert_eq!(drift.kind, StabilityKind::Drift);
    assert!(!drift.stable_case_allowed);

    let unknown = decide_stability(&ReplayObservation {
        first: CandidateVerdictKind::Hit,
        second: CandidateVerdictKind::Unknown,
        fields_stable: true,
    });
    assert_eq!(unknown.kind, StabilityKind::Unknown);
    assert!(!unknown.stable_case_allowed);

    let stable = decide_stability(&ReplayObservation {
        first: CandidateVerdictKind::Hit,
        second: CandidateVerdictKind::Hit,
        fields_stable: true,
    });
    assert_eq!(stable.kind, StabilityKind::Stable);
    assert!(stable.stable_case_allowed);
}
