use datarepro_core::candidate_verdict::CandidateVerdictKind;
use datarepro_core::case_verify::{
    judge_quick_verify, QuickVerifyConclusion, QuickVerifyObservation,
};

fn pass() -> QuickVerifyObservation {
    QuickVerifyObservation {
        execution_ok: true,
        target_kind: CandidateVerdictKind::Miss,
        failed_positive_count: 0,
        positive_count: 2,
        extra_change_count: 0,
        rule_failure_count: 0,
    }
}

#[test]
fn correct_candidate_is_quick_pass_not_full_pass() {
    let judged = judge_quick_verify(&pass());
    assert_eq!(judged.conclusion, QuickVerifyConclusion::QuickPass);
    assert_eq!(judged.original_target, CandidateVerdictKind::Miss);
    assert!(judged.positives_passed);
    assert_eq!(judged.scope, "quick");
    assert!(!judged.full_scope_executed);
    assert!(!judged.full_pass);
}

#[test]
fn empty_import_target_gone_but_positives_fail() {
    let mut obs = pass();
    obs.failed_positive_count = 2;
    obs.extra_change_count = 2;
    let judged = judge_quick_verify(&obs);
    assert_eq!(
        judged.conclusion,
        QuickVerifyConclusion::TargetGonePositivesFailed
    );
    assert_eq!(judged.original_target, CandidateVerdictKind::Miss);
    assert!(!judged.positives_passed);
    assert!(!judged.full_pass);
}

#[test]
fn remaining_target_extra_changes_rules_and_crash_cannot_pass() {
    let mut remain = pass();
    remain.target_kind = CandidateVerdictKind::Hit;
    assert_eq!(
        judge_quick_verify(&remain).conclusion,
        QuickVerifyConclusion::OriginalIssueRemains
    );

    let mut extra = pass();
    extra.extra_change_count = 1;
    assert_eq!(
        judge_quick_verify(&extra).conclusion,
        QuickVerifyConclusion::ExtraChanges
    );

    let mut rules = pass();
    rules.rule_failure_count = 1;
    assert_eq!(
        judge_quick_verify(&rules).conclusion,
        QuickVerifyConclusion::RuleFailed
    );

    let mut crashed = pass();
    crashed.execution_ok = false;
    crashed.target_kind = CandidateVerdictKind::Unknown;
    assert_eq!(
        judge_quick_verify(&crashed).conclusion,
        QuickVerifyConclusion::ExecutionFailed
    );
    assert!(!judge_quick_verify(&crashed).full_pass);
}
