use datarepro_core::contract::SourceRef;
use datarepro_core::source_trace::{trace_output_record, InputKeyRow, SourceConfidence};

fn source(logical: u64, physical: u64) -> SourceRef {
    SourceRef {
        sheet: None,
        logical_row: logical,
        physical_start_row: physical,
        physical_end_row: physical,
        origin_row: Some(logical),
    }
}

fn input(logical: u64, physical: u64, key: &str) -> InputKeyRow {
    InputKeyRow {
        logical_row: logical,
        physical_start_row: physical,
        physical_end_row: physical,
        origin_row: Some(logical),
        key_token: Some(key.into()),
    }
}

#[test]
fn adapter_sources_are_direct_and_keep_merged_origin_rows() {
    let trace = trace_output_record(
        "snp_right",
        12,
        Some("k:123".into()),
        &[source(44, 45), source(799, 800)],
        &[input(44, 45, "k:123"), input(799, 800, "k:123")],
    );
    assert_eq!(trace.confidence, SourceConfidence::Direct);
    assert_eq!(trace.ordinal, 12);
    let origins: Vec<_> = trace.sources.iter().map(|s| s.origin_row).collect();
    assert_eq!(origins, [Some(44), Some(799)]);
    assert!(trace.inferred_inputs.is_empty());
}

#[test]
fn missing_sources_infer_by_exact_key_only() {
    let trace = trace_output_record(
        "snp_right",
        3,
        Some("k:00123".into()),
        &[],
        &[
            input(1, 2, "k:00123"),
            input(2, 3, "k:123"),
            input(3, 4, "k:00123"),
        ],
    );
    assert_eq!(trace.confidence, SourceConfidence::Inferred);
    assert!(trace.sources.is_empty());
    let rows: Vec<_> = trace
        .inferred_inputs
        .iter()
        .map(|r| r.logical_row)
        .collect();
    assert_eq!(rows, [1, 3]);
}

#[test]
fn missing_sources_without_exact_key_match_are_unknown() {
    let trace = trace_output_record(
        "snp_left",
        8,
        Some("k:missing".into()),
        &[],
        &[input(1, 2, "k:00123")],
    );
    assert_eq!(trace.confidence, SourceConfidence::Unknown);
    assert!(trace.sources.is_empty());
    assert!(trace.inferred_inputs.is_empty());
}

#[test]
fn invalid_key_without_sources_is_unknown() {
    let trace = trace_output_record("snp_left", 9, None, &[], &[input(1, 2, "k:00123")]);
    assert_eq!(trace.confidence, SourceConfidence::Unknown);
    assert!(trace.inferred_inputs.is_empty());
}
