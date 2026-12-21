use std::fs;
use std::path::PathBuf;

use datarepro_core::contract::{
    manifest_is_acceptable_for_compare, parse_and_validate_event, parse_and_validate_manifest,
    parse_and_validate_record_line, parse_and_validate_request, CommitStatus, ContractError,
    RunEventKind, SnapshotSourceKind, TypedValue,
};

fn contracts_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("tests")
        .join("fixtures")
        .join("contracts")
        .join("v1")
}

fn read_fixture(name: &str) -> String {
    fs::read_to_string(contracts_dir().join(name)).expect("read contract fixture")
}

#[test]
fn valid_request_roundtrips_and_tolerates_optional_new_fields() {
    let base_raw = read_fixture("valid_request.json");
    let extra_raw = read_fixture("valid_request_with_optional_fields.json");

    let req = parse_and_validate_request(&base_raw).expect("valid request");
    let reserialized = serde_json::to_string(&req).expect("serialize request");
    let roundtripped = parse_and_validate_request(&reserialized).expect("roundtrip request");
    assert_eq!(req, roundtripped);

    let extra_req =
        parse_and_validate_request(&extra_raw).expect("request with optional new fields");
    // 除 minor=1 外，所有核心业务字段完全一致，新增可选字段不改变既有结论
    assert_eq!(req.invocation_id, extra_req.invocation_id);
    assert_eq!(req.input_path, extra_req.input_path);
    assert_eq!(req.seed_ref, extra_req.seed_ref);
    assert_eq!(req.profile_ref, extra_req.profile_ref);
    assert_eq!(extra_req.protocol.0.major, 1);
    assert_eq!(extra_req.protocol.0.minor, 1);
}

#[test]
fn valid_record_line_roundtrips_preserving_decimal_null_missing_and_sources() {
    let raw = read_fixture("valid_record_line.json");
    let rec = parse_and_validate_record_line(&raw).expect("valid record");
    assert_eq!(rec.ordinal, 1);
    assert_eq!(
        rec.fields.get("sku"),
        Some(&TypedValue::Text("00123".to_string()))
    );
    assert_eq!(
        rec.fields.get("amount"),
        Some(&TypedValue::Decimal("495.00".to_string()))
    );
    assert_eq!(rec.fields.get("memo"), Some(&TypedValue::Null));
    assert_eq!(rec.fields.get("optional_tag"), Some(&TypedValue::Missing));
    assert_eq!(rec.source_refs.len(), 1);
    assert_eq!(rec.source_refs[0].logical_row, 799);

    let json = serde_json::to_string(&rec).expect("serialize record");
    let roundtripped = parse_and_validate_record_line(&json).expect("roundtrip record");
    assert_eq!(rec, roundtripped);
}

#[test]
fn valid_manifests_distinguish_committed_import_and_external_export() {
    let committed_raw = read_fixture("valid_manifest_committed.json");
    let committed = parse_and_validate_manifest(&committed_raw).expect("valid committed manifest");
    assert_eq!(committed.source_kind, SnapshotSourceKind::CommittedImport);
    assert_eq!(committed.commit_status, CommitStatus::Committed);
    assert!(manifest_is_acceptable_for_compare(&committed).is_ok());

    let committed_rt =
        parse_and_validate_manifest(&serde_json::to_string(&committed).unwrap()).unwrap();
    assert_eq!(committed, committed_rt);

    let external_raw = read_fixture("valid_manifest_external_export.json");
    let external = parse_and_validate_manifest(&external_raw).expect("valid external manifest");
    assert_eq!(external.source_kind, SnapshotSourceKind::ExternalExport);
    assert_eq!(external.commit_status, CommitStatus::Unverified);
    assert!(manifest_is_acceptable_for_compare(&external).is_ok());
}

#[test]
fn negative_unknown_major_version_pinpoints_protocol_major_field() {
    let raw = read_fixture("invalid_request_unknown_major.json");
    let err = parse_and_validate_request(&raw).expect_err("unknown major must fail");
    let ContractError::ValidationFailed(violations) = err else {
        panic!("expected ValidationFailed, got {err:?}");
    };
    assert!(
        violations
            .iter()
            .any(|v| v.field_path == "protocol.major" && v.code == "UNSUPPORTED_PROTOCOL_MAJOR"),
        "unexpected violations: {violations:?}"
    );
}

#[test]
fn negative_missing_invocation_id_pinpoints_field() {
    let raw = read_fixture("invalid_request_missing_invocation_id.json");
    let err = parse_and_validate_request(&raw).expect_err("missing invocation_id must fail");
    let ContractError::ValidationFailed(violations) = err else {
        panic!("expected ValidationFailed, got {err:?}");
    };
    assert!(
        violations
            .iter()
            .any(|v| v.field_path == "invocation_id" && v.code == "REQUIRED_FIELD_MISSING"),
        "unexpected violations: {violations:?}"
    );
}

#[test]
fn negative_float_decimal_pinpoints_exact_amount_value_field() {
    let raw = read_fixture("invalid_record_float_decimal.json");
    let err = parse_and_validate_record_line(&raw).expect_err("float decimal must fail");
    let ContractError::ValidationFailed(violations) = err else {
        panic!("expected ValidationFailed, got {err:?}");
    };
    assert!(
        violations
            .iter()
            .any(|v| v.field_path == "fields.amount.value" && v.code == "DECIMAL_MUST_BE_STRING"),
        "unexpected violations: {violations:?}"
    );
}

#[test]
fn negative_external_export_claiming_committed_and_inverted_source_range_are_rejected() {
    let bad_manifest = r#"{
      "protocol": 1,
      "source_kind": "external_export",
      "status": "succeeded",
      "commit_status": "committed",
      "row_count": 1,
      "fields": [{"name":"sku","field_type":"text"}],
      "records_digest": "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
    }"#;
    let err = parse_and_validate_manifest(bad_manifest).expect_err("must reject fake commit");
    assert!(err.violations().iter().any(|v| {
        v.field_path == "commit_status" && v.code == "EXTERNAL_EXPORT_CANNOT_CLAIM_COMMITTED"
    }));

    let bad_source = r#"{
      "ordinal": 1,
      "fields": {"sku": {"type": "text", "value": "A"}},
      "source_refs": [{"logical_row": 1, "physical_start_row": 5, "physical_end_row": 4}]
    }"#;
    let err = parse_and_validate_record_line(bad_source).expect_err("must reject inverted range");
    assert!(err.violations().iter().any(|v| {
        v.field_path == "source_refs[0].physical_end_row" && v.code == "INVALID_ROW_RANGE"
    }));
}

#[test]
fn valid_event_roundtrips_and_rejects_zero_seq() {
    let ok_ev = r#"{
      "protocol": 1,
      "run_id": "run-001",
      "seq": 1,
      "stage": "preflight",
      "timestamp_utc": "2026-12-21T12:00:00Z",
      "event": "started",
      "payload": {"mode": "dual_import"},
      "extra_ui_hint": true
    }"#;
    let ev = parse_and_validate_event(ok_ev).expect("valid event");
    assert_eq!(ev.seq, 1);
    assert_eq!(ev.event, RunEventKind::Started);
    let rt = parse_and_validate_event(&serde_json::to_string(&ev).unwrap()).unwrap();
    assert_eq!(ev, rt);

    let bad_ev = r#"{
      "protocol": 1,
      "run_id": "run-001",
      "seq": 0,
      "stage": "preflight",
      "timestamp_utc": "2026-12-21T12:00:00Z",
      "event": "started"
    }"#;
    let err = parse_and_validate_event(bad_ev).expect_err("seq 0 must fail");
    assert!(err
        .violations()
        .iter()
        .any(|v| v.field_path == "seq" && v.code == "INVALID_EVENT_SEQ"));
}
