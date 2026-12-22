use datarepro_core::diff::{DiffItem, DiffKind, DiffSeverity};
use datarepro_core::target::{
    evaluate_target, freeze_target, TargetBinding, TargetError, TargetVerdict,
};

fn binding(profile: &str, seed: &str) -> TargetBinding {
    TargetBinding {
        profile_digest: profile.into(),
        seed_digest: seed.into(),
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

#[test]
fn f09_t01_two_conditions_miss_when_only_missing_remains() {
    let selected = [
        item(DiffKind::Missing, "k:00123", None, None, None),
        item(
            DiffKind::Modified,
            "k:123",
            Some("qty"),
            Some("7"),
            Some("2"),
        ),
    ];
    let target = freeze_target(&selected, &[], binding("rules-a", "seed-a")).unwrap();
    let observed = [item(DiffKind::Missing, "k:00123", None, None, None)];
    assert_eq!(
        evaluate_target(&target, &observed, &binding("rules-a", "seed-a")).unwrap(),
        TargetVerdict::Miss
    );
}

#[test]
fn f09_t03_unrelated_diffs_and_row_count_do_not_break_hit() {
    let selected = [
        item(DiffKind::Missing, "k:00123", None, None, None),
        item(
            DiffKind::Modified,
            "k:123",
            Some("qty"),
            Some("7"),
            Some("2"),
        ),
    ];
    let target = freeze_target(&selected, &[], binding("rules-a", "seed-a")).unwrap();
    let observed = [
        item(DiffKind::Missing, "k:00123", None, None, None),
        item(
            DiffKind::Modified,
            "k:123",
            Some("qty"),
            Some("7"),
            Some("2"),
        ),
        item(DiffKind::Added, "k:extra", None, None, None),
        item(
            DiffKind::Modified,
            "k:other",
            Some("amount"),
            Some("1.00"),
            Some("2.00"),
        ),
    ];
    assert_eq!(
        evaluate_target(&target, &observed, &binding("rules-a", "seed-a")).unwrap(),
        TargetVerdict::Hit
    );
    let encoded = serde_json::to_value(&target).unwrap();
    assert!(encoded.get("run_id").is_none());
    assert!(encoded.get("total_rows").is_none());
    assert!(encoded.get("left_ordinals").is_none());
}

#[test]
fn ambiguous_ignored_and_binding_change_are_rejected() {
    let ambiguous = item(DiffKind::AmbiguousGroup, "k:dup", None, None, None);
    assert_eq!(
        freeze_target(&[ambiguous], &[], binding("rules-a", "seed-a")).unwrap_err(),
        TargetError::UnsupportedKind("ambiguous_group".into())
    );

    let ignored = item(
        DiffKind::Modified,
        "k:123",
        Some("updated_at"),
        Some("a"),
        Some("b"),
    );
    assert_eq!(
        freeze_target(
            &[ignored],
            &["updated_at".into()],
            binding("rules-a", "seed-a")
        )
        .unwrap_err(),
        TargetError::IgnoredField("updated_at".into())
    );

    let selected = [item(DiffKind::Missing, "k:00123", None, None, None)];
    let target = freeze_target(&selected, &[], binding("rules-a", "seed-a")).unwrap();
    assert_eq!(
        evaluate_target(&target, &selected, &binding("rules-b", "seed-a")).unwrap_err(),
        TargetError::BindingMismatch
    );
    assert_eq!(
        evaluate_target(&target, &selected, &binding("rules-a", "seed-b")).unwrap_err(),
        TargetError::BindingMismatch
    );
}
