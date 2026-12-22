use datarepro_core::candidate_verdict::CandidateVerdictKind;
use datarepro_core::case_verify::{
    judge_full_verify, judge_quick_verify, merge_verify_scopes, CombinedVerifyConclusion,
    FullVerifyConclusion, FullVerifyObservation, OriginalStatus, QuickVerifyObservation,
};

fn quick_pass() -> datarepro_core::case_verify::QuickVerifyJudgment {
    judge_quick_verify(&QuickVerifyObservation {
        execution_ok: true,
        target_kind: CandidateVerdictKind::Miss,
        failed_positive_count: 0,
        positive_count: 2,
        extra_change_count: 0,
        rule_failure_count: 0,
    })
}

fn full_ok() -> FullVerifyObservation {
    FullVerifyObservation {
        original: OriginalStatus::Present,
        execution_ok: true,
        commit_ok: true,
        target_kind: CandidateVerdictKind::Miss,
        failed_positive_count: 0,
        baseline_failed_positive_count: 0,
        positive_count: 2,
        extra_change_count: 0,
        rule_failure_count: 0,
    }
}

#[test]
fn correct_candidate_full_pass_requires_both_scopes() {
    let full = judge_full_verify(&full_ok());
    assert_eq!(full.conclusion, FullVerifyConclusion::FullItemPass);
    assert!(full.full_scope_executed);
    let merged = merge_verify_scopes(&quick_pass(), &full);
    assert_eq!(merged.conclusion, CombinedVerifyConclusion::FullPass);
    assert!(merged.full_pass);
}

#[test]
fn small_sample_pass_but_original_new_error_fails_full() {
    let mut obs = full_ok();
    obs.extra_change_count = 1;
    let full = judge_full_verify(&obs);
    assert_eq!(full.conclusion, FullVerifyConclusion::NewErrors);
    let merged = merge_verify_scopes(&quick_pass(), &full);
    assert_eq!(merged.conclusion, CombinedVerifyConclusion::NewErrors);
    assert!(!merged.full_pass);
}

#[test]
fn missing_original_commit_failure_and_both_wrong_are_distinct() {
    let mut missing = full_ok();
    missing.original = OriginalStatus::Missing;
    missing.execution_ok = false;
    let missing_full = judge_full_verify(&missing);
    assert_eq!(
        missing_full.conclusion,
        FullVerifyConclusion::MissingOriginal
    );
    assert!(!missing_full.full_scope_executed);
    let missing_merged = merge_verify_scopes(&quick_pass(), &missing_full);
    assert_eq!(
        missing_merged.conclusion,
        CombinedVerifyConclusion::MissingOriginal
    );
    assert!(!missing_merged.full_pass);

    let mut commit = full_ok();
    commit.commit_ok = false;
    commit.execution_ok = false;
    commit.target_kind = CandidateVerdictKind::Unknown;
    assert_eq!(
        judge_full_verify(&commit).conclusion,
        FullVerifyConclusion::CommitFailed
    );

    let mut both = full_ok();
    both.failed_positive_count = 1;
    both.baseline_failed_positive_count = 1;
    assert_eq!(
        judge_full_verify(&both).conclusion,
        FullVerifyConclusion::BothWrong
    );
    assert_ne!(
        judge_full_verify(&both).conclusion,
        FullVerifyConclusion::TargetGonePositivesFailed
    );
}
