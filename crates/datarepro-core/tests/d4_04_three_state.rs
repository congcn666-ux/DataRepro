use datarepro_core::candidate_verdict::{
    judge_candidate, CandidateObservation, CandidateVerdictKind, SideRunStatus,
};
use datarepro_core::diff::{DiffItem, DiffKind, DiffSeverity};
use datarepro_core::target::{freeze_target, TargetBinding};

fn binding() -> TargetBinding {
    TargetBinding {
        profile_digest: "rules-a".into(),
        seed_digest: "seed-a".into(),
    }
}

fn item(
    kind: DiffKind,
    key: &str,
    field: Option<&str>,
    left: Option<&str>,
    right: Option<&str>,
) -> DiffItem {
    DiffItem {
        diff_id: format!("diff_{key}_{}", field.unwrap_or("row")),
        kind,
        severity: DiffSeverity::Unapproved,
        key_token: key.into(),
        field: field.map(str::to_string),
        left_ordinals: vec![1],
        right_ordinals: vec![1],
        left_value: left.map(str::to_string),
        right_value: right.map(str::to_string),
        left_canonical_value: left.map(str::to_string),
        right_canonical_value: right.map(str::to_string),
        matched_rule_id: None,
        detail: String::new(),
    }
}

fn combined_target() -> datarepro_core::target::FrozenTarget {
    freeze_target(
        &[
            item(DiffKind::Missing, "k:00123", None, None, None),
            item(
                DiffKind::Modified,
                "k:123",
                Some("amount"),
                Some("125.00"),
                Some("495.00"),
            ),
        ],
        &[],
        binding(),
    )
    .unwrap()
}

fn valid_obs<'a>(diffs: &'a [DiffItem]) -> CandidateObservation<'a> {
    CandidateObservation {
        left: SideRunStatus::Valid,
        right: SideRunStatus::Valid,
        diffs,
        binding: binding(),
        drifted: false,
    }
}

#[test]
fn both_valid_and_all_conditions_are_hit() {
    let target = combined_target();
    let diffs = [
        item(DiffKind::Missing, "k:00123", None, None, None),
        item(
            DiffKind::Modified,
            "k:123",
            Some("amount"),
            Some("125.00"),
            Some("495.00"),
        ),
        item(DiffKind::Added, "k:extra", None, None, None),
    ];
    let verdict = judge_candidate(&target, &valid_obs(&diffs));
    assert_eq!(verdict.kind, CandidateVerdictKind::Hit);
}

#[test]
fn missing_one_condition_is_miss() {
    let target = combined_target();
    let diffs = [item(DiffKind::Missing, "k:00123", None, None, None)];
    let verdict = judge_candidate(&target, &valid_obs(&diffs));
    assert_eq!(verdict.kind, CandidateVerdictKind::Miss);
}

#[test]
fn timeout_or_failure_is_unknown_and_does_not_replace_original_fault() {
    let target = combined_target();
    let diffs = [item(DiffKind::Missing, "k:00123", None, None, None)];
    let timeout = judge_candidate(
        &target,
        &CandidateObservation {
            left: SideRunStatus::Valid,
            right: SideRunStatus::Timeout {
                reason: "导入器超时".into(),
            },
            diffs: &diffs,
            binding: binding(),
            drifted: false,
        },
    );
    assert_eq!(timeout.kind, CandidateVerdictKind::Unknown);
    assert!(timeout.reason.contains("超时"));

    let failed = judge_candidate(
        &target,
        &CandidateObservation {
            left: SideRunStatus::Valid,
            right: SideRunStatus::Failed {
                reason: "导入器抛出异常".into(),
            },
            diffs: &[],
            binding: binding(),
            drifted: false,
        },
    );
    assert_eq!(failed.kind, CandidateVerdictKind::Unknown);
    assert!(failed.reason.contains("失败"));
}

#[test]
fn incomparable_target_key_is_unknown_with_reason() {
    let target = combined_target();
    let diffs = [
        item(DiffKind::AmbiguousGroup, "k:00123", None, None, None),
        item(
            DiffKind::Modified,
            "k:123",
            Some("amount"),
            Some("125.00"),
            Some("495.00"),
        ),
    ];
    let verdict = judge_candidate(&target, &valid_obs(&diffs));
    assert_eq!(verdict.kind, CandidateVerdictKind::Unknown);
    assert!(verdict.reason.contains("不可比较"));
}

#[test]
fn drift_or_binding_change_is_unknown() {
    let target = combined_target();
    let diffs = [
        item(DiffKind::Missing, "k:00123", None, None, None),
        item(
            DiffKind::Modified,
            "k:123",
            Some("amount"),
            Some("125.00"),
            Some("495.00"),
        ),
    ];
    let drifted = judge_candidate(
        &target,
        &CandidateObservation {
            drifted: true,
            ..valid_obs(&diffs)
        },
    );
    assert_eq!(drifted.kind, CandidateVerdictKind::Unknown);

    let rebound = judge_candidate(
        &target,
        &CandidateObservation {
            binding: TargetBinding {
                profile_digest: "rules-a".into(),
                seed_digest: "seed-b".into(),
            },
            ..valid_obs(&diffs)
        },
    );
    assert_eq!(rebound.kind, CandidateVerdictKind::Unknown);
}
