use datarepro_core::case_expect::{
    freeze_case_expectation, BaselineConfirmation, CaseBinding, CaseDraftKind,
    CaseExpectationRequest, CaseSampleStatus, PositiveExpectation,
};
use datarepro_core::diff::DiffKind;
use datarepro_core::target::{FrozenTarget, TargetBinding, TargetCondition};

fn binding() -> CaseBinding {
    CaseBinding {
        sample_digest: "sha256:sample".into(),
        profile_digest: "sha256:profile".into(),
        seed_digest: "sha256:seed".into(),
        left_build: "adapter-a@1".into(),
        right_build: "adapter-b@1".into(),
    }
}

fn forbidden() -> FrozenTarget {
    FrozenTarget {
        binding: TargetBinding {
            profile_digest: "sha256:profile".into(),
            seed_digest: "sha256:seed".into(),
        },
        conditions: vec![TargetCondition {
            kind: DiffKind::Missing,
            key_token: "sku=00123".into(),
            field: None,
            left_canonical_value: None,
            right_canonical_value: None,
        }],
    }
}

fn s1_positives() -> Vec<PositiveExpectation> {
    vec![
        PositiveExpectation {
            sku: "123".into(),
            qty: 10,
        },
        PositiveExpectation {
            sku: "00123".into(),
            qty: 25,
        },
    ]
}

fn request() -> CaseExpectationRequest {
    CaseExpectationRequest {
        sample: CaseSampleStatus {
            independently_rechecked: true,
            stable: true,
            sample_digest: "sha256:sample".into(),
        },
        binding: binding(),
        positives: s1_positives(),
        forbidden: forbidden(),
        confirmation: BaselineConfirmation {
            confirmed: true,
            note: "S1 基准两条独立货号数量已确认".into(),
        },
        baseline_rule_failures: vec![],
        required_skus: vec!["123".into(), "00123".into()],
    }
}

#[test]
fn s1_formal_expectation_keeps_two_independent_skus_and_qty() {
    let draft = freeze_case_expectation(&request()).unwrap();
    assert_eq!(draft.kind, CaseDraftKind::Formal);
    assert_eq!(draft.positives.len(), 2);
    assert_eq!(draft.positives[0].sku, "123");
    assert_eq!(draft.positives[0].qty, 10);
    assert_eq!(draft.positives[1].sku, "00123");
    assert_eq!(draft.positives[1].qty, 25);
    assert_eq!(draft.forbidden.conditions.len(), 1);
}

#[test]
fn unverified_or_unstable_sample_stays_investigation() {
    let mut unverified = request();
    unverified.sample.independently_rechecked = false;
    let draft = freeze_case_expectation(&unverified).unwrap();
    assert_eq!(draft.kind, CaseDraftKind::Investigation);
    assert!(draft.reason.contains("独立复验"));

    let mut unstable = request();
    unstable.sample.stable = false;
    let draft = freeze_case_expectation(&unstable).unwrap();
    assert_eq!(draft.kind, CaseDraftKind::Investigation);
    assert!(draft.reason.contains("不稳定"));
}

#[test]
fn conflicting_or_rule_breaking_baseline_cannot_become_formal() {
    let mut missing = request();
    missing.positives = vec![PositiveExpectation {
        sku: "123".into(),
        qty: 25,
    }];
    let draft = freeze_case_expectation(&missing).unwrap();
    assert_eq!(draft.kind, CaseDraftKind::Investigation);
    assert!(draft.reason.contains("00123"));

    let mut duplicate = request();
    duplicate.positives.push(PositiveExpectation {
        sku: "123".into(),
        qty: 25,
    });
    let draft = freeze_case_expectation(&duplicate).unwrap();
    assert_eq!(draft.kind, CaseDraftKind::Investigation);
    assert!(draft.reason.contains("冲突"));

    let mut broken = request();
    broken.baseline_rule_failures = vec!["数量不能为负".into()];
    let draft = freeze_case_expectation(&broken).unwrap();
    assert_eq!(draft.kind, CaseDraftKind::Investigation);
    assert!(draft.reason.contains("必需规则"));
    assert_eq!(draft.positives[0].qty, 10);
}
