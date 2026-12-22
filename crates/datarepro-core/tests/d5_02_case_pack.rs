use datarepro_core::case_expect::{
    freeze_case_expectation, s1_required_positives, BaselineConfirmation, CaseBinding,
    CaseExpectationRequest, CaseSampleStatus,
};
use datarepro_core::case_pack::{
    manifest_from_formal_draft, rebind_case_aliases, validate_case_pack_manifest, CasePackError,
};
use datarepro_core::diff::DiffKind;
use datarepro_core::target::{FrozenTarget, TargetBinding, TargetCondition};

fn formal_draft() -> datarepro_core::case_expect::CaseExpectationDraft {
    freeze_case_expectation(&CaseExpectationRequest {
        sample: CaseSampleStatus {
            independently_rechecked: true,
            stable: true,
            sample_digest: "sha256:sample".into(),
        },
        binding: CaseBinding {
            sample_digest: "sha256:sample".into(),
            profile_digest: "sha256:profile".into(),
            seed_digest: "sha256:seed".into(),
            left_build: "sha256:left".into(),
            right_build: "sha256:right".into(),
        },
        positives: s1_required_positives(),
        forbidden: FrozenTarget {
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
        },
        confirmation: BaselineConfirmation {
            confirmed: true,
            note: "S1 基准两条独立货号数量已确认".into(),
        },
        baseline_rule_failures: vec![],
        required_positives: s1_required_positives(),
    })
    .unwrap()
}

#[test]
fn formal_manifest_uses_relative_refs_and_aliases() {
    let manifest =
        manifest_from_formal_draft("case-s1", &formal_draft(), "sample-a", "sample-b").unwrap();
    assert_eq!(manifest.protocol, 1);
    assert_eq!(manifest.sample_ref, "sample.csv");
    assert_eq!(manifest.left_adapter.alias, "sample-a");
    assert_eq!(manifest.positives, s1_required_positives());
    validate_case_pack_manifest(&manifest).unwrap();
}

#[test]
fn rebound_aliases_keep_sample_and_rule_digests() {
    let manifest =
        manifest_from_formal_draft("case-s1", &formal_draft(), "sample-a", "sample-b").unwrap();
    let rebound = rebind_case_aliases(&manifest, "本机甲", "本机乙").unwrap();
    assert_eq!(rebound.left_adapter.alias, "本机甲");
    assert_eq!(rebound.right_adapter.alias, "本机乙");
    assert_eq!(rebound.sample_digest, manifest.sample_digest);
    assert_eq!(rebound.profile_digest, manifest.profile_digest);
}

#[test]
fn absolute_path_command_secret_and_unknown_protocol_are_rejected() {
    let mut manifest =
        manifest_from_formal_draft("case-s1", &formal_draft(), "sample-a", "sample-b").unwrap();
    manifest.sample_ref = "C:\\temp\\sample.csv".into();
    assert!(matches!(
        validate_case_pack_manifest(&manifest),
        Err(CasePackError::AbsolutePath { .. })
    ));

    manifest.sample_ref = "sample.csv".into();
    manifest.left_adapter.alias = "powershell -file run.ps1".into();
    assert!(matches!(
        validate_case_pack_manifest(&manifest),
        Err(CasePackError::ForbiddenContent { .. })
    ));

    manifest.left_adapter.alias = "sample-a".into();
    manifest.case_id = "password-case".into();
    assert!(matches!(
        validate_case_pack_manifest(&manifest),
        Err(CasePackError::ForbiddenContent { .. })
    ));

    manifest.case_id = "case-s1".into();
    manifest.protocol = 2;
    assert_eq!(
        validate_case_pack_manifest(&manifest),
        Err(CasePackError::UnknownProtocol(2))
    );
}

#[test]
fn investigation_draft_cannot_be_packed() {
    let mut draft = formal_draft();
    draft.kind = datarepro_core::case_expect::CaseDraftKind::Investigation;
    assert_eq!(
        manifest_from_formal_draft("case-s1", &draft, "sample-a", "sample-b"),
        Err(CasePackError::NotFormal)
    );
}
