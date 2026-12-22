//! D4-01：快照记录保留全部来源行。
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use datarepro_core::canonical::{CanonicalValue, CompositeKey};
use datarepro_core::contract::{
    CommitStatus, CompletionManifest, FieldSchema, FieldType, InvocationStatus, NegotiatedVersion,
    ProtocolVersion, RecordLine, SnapshotSourceKind, SourceRef, TypedValue,
};
use datarepro_core::rules::{compile_contract, CompareContract, FieldRuleSpec, TextNormalization};
use datarepro_core::source_trace::{InputKeyRow, SourceConfidence};
use datarepro_core::tabular::CsvReadOptions;
use datarepro_infra::commit_accept::AcceptedCommit;
use datarepro_infra::hash::sha256_file_prefixed;
use datarepro_infra::snapshot_store::{SnapshotSide, SnapshotStore};
use datarepro_infra::source_trace::{index_csv_input_keys, trace_stored_record};
use rusqlite::Connection;

fn temp_dir(label: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("datarepro_d4_01_{}_{}", label, std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn compiled() -> datarepro_core::rules::CompiledContract {
    let map = BTreeMap::from([("sku".into(), "sku".into()), ("qty".into(), "qty".into())]);
    compile_contract(&CompareContract {
        protocol: 1,
        input_mapping: map.clone(),
        left_mapping: map.clone(),
        right_mapping: map,
        fields: vec![
            FieldRuleSpec {
                canonical_name: "sku".into(),
                field_type: FieldType::Text,
                text_norm: TextNormalization::default(),
                decimal: None,
                date_format: None,
                null_markers: vec![],
            },
            FieldRuleSpec {
                canonical_name: "qty".into(),
                field_type: FieldType::Integer,
                text_norm: TextNormalization::default(),
                decimal: None,
                date_format: None,
                null_markers: vec![],
            },
        ],
        business_keys: vec!["sku".into()],
        ignored_fields: vec![],
        allowed_changes: vec![],
        assertions: vec![],
        protected_target_fields: vec![],
    })
    .unwrap()
}

fn sku_token(sku: &str) -> String {
    let mut fields = BTreeMap::new();
    fields.insert("sku".into(), CanonicalValue::Text(sku.into()));
    CompositeKey::build(&["sku".into()], &fields).unwrap().token
}

fn source(logical: u64, physical: u64) -> SourceRef {
    SourceRef {
        sheet: None,
        logical_row: logical,
        physical_start_row: physical,
        physical_end_row: physical,
        origin_row: Some(logical),
    }
}

fn record_line(ordinal: u64, sku: &str, qty: i64, source_refs: Vec<SourceRef>) -> String {
    serde_json::to_string(&RecordLine {
        ordinal,
        fields: BTreeMap::from([
            ("sku".into(), TypedValue::Text(sku.into())),
            ("qty".into(), TypedValue::Integer(qty)),
        ]),
        source_refs,
    })
    .unwrap()
}

fn accepted_commit(dir: &Path, lines: &[String]) -> AcceptedCommit {
    let records_path = dir.join("records.jsonl");
    fs::write(&records_path, format!("{}\n", lines.join("\n"))).unwrap();
    AcceptedCommit {
        manifest: CompletionManifest {
            protocol: NegotiatedVersion(ProtocolVersion::v1()),
            source_kind: SnapshotSourceKind::CommittedImport,
            invocation_id: Some("inv_d4_01".into()),
            build_id: Some("v1".into()),
            status: InvocationStatus::Succeeded,
            commit_status: CommitStatus::Committed,
            row_count: lines.len() as u64,
            fields: vec![
                FieldSchema {
                    name: "sku".into(),
                    field_type: FieldType::Text,
                    nullable: false,
                },
                FieldSchema {
                    name: "qty".into(),
                    field_type: FieldType::Integer,
                    nullable: false,
                },
            ],
            records_digest: sha256_file_prefixed(&records_path).unwrap(),
            records_file: "records.jsonl".into(),
            diagnostics: None,
        },
        records_path,
    }
}

#[test]
fn committed_snapshot_keeps_all_source_refs_including_merged_rows() {
    let dir = temp_dir("keep_all");
    let accepted = accepted_commit(
        &dir,
        &[
            record_line(1, "00123", 1, vec![source(1, 2)]),
            record_line(2, "123", 2, vec![source(44, 45), source(799, 800)]),
            record_line(3, "P0001", 3, vec![]),
        ],
    );
    let db = dir.join("snapshots.sqlite");
    let mut store = SnapshotStore::open(&db).unwrap();
    let summary = store
        .ingest_accepted_commit(SnapshotSide::Right, &accepted, &compiled(), None)
        .unwrap();
    drop(store);

    let store = SnapshotStore::open(&db).unwrap();
    let merged = store
        .find_records_by_key(&summary.snapshot_id, &sku_token("123"))
        .unwrap();
    assert_eq!(merged.len(), 1);
    let origins: Vec<_> = merged[0]
        .source_refs
        .iter()
        .map(|s| {
            (
                s.logical_row,
                s.origin_row,
                s.physical_start_row,
                s.physical_end_row,
            )
        })
        .collect();
    assert_eq!(
        origins,
        [(44, Some(44), 45, 45), (799, Some(799), 800, 800)]
    );
    assert_eq!(merged[0].source_ref.origin_row, Some(44));

    let missing = store
        .find_records_by_key(&summary.snapshot_id, &sku_token("P0001"))
        .unwrap();
    assert_eq!(missing.len(), 1);
    assert!(missing[0].source_refs.is_empty());
    assert_eq!(missing[0].source_ref.origin_row, None);
    assert_eq!(missing[0].source_ref.logical_row, 3);

    let inputs = [
        InputKeyRow {
            logical_row: 44,
            physical_start_row: 45,
            physical_end_row: 45,
            origin_row: Some(44),
            key_token: Some(sku_token("123")),
        },
        InputKeyRow {
            logical_row: 799,
            physical_start_row: 800,
            physical_end_row: 800,
            origin_row: Some(799),
            key_token: Some(sku_token("123")),
        },
        InputKeyRow {
            logical_row: 3,
            physical_start_row: 4,
            physical_end_row: 4,
            origin_row: Some(3),
            key_token: Some(sku_token("P0001")),
        },
    ];
    let direct = trace_stored_record(&merged[0], &inputs);
    assert_eq!(direct.confidence, SourceConfidence::Direct);
    let origins: Vec<_> = direct.sources.iter().map(|s| s.origin_row).collect();
    assert_eq!(origins, [Some(44), Some(799)]);

    let inferred = trace_stored_record(&missing[0], &inputs);
    assert_eq!(inferred.confidence, SourceConfidence::Inferred);
    assert!(inferred.sources.is_empty());
    assert_eq!(inferred.inferred_inputs[0].origin_row, Some(3));
    assert_eq!(missing[0].source_ref.logical_row, 3);

    drop(store);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn legacy_snapshot_without_source_refs_json_is_readable() {
    let dir = temp_dir("legacy");
    let db = dir.join("snapshots.sqlite");
    {
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch(
            "CREATE TABLE snapshots (
                snapshot_id TEXT PRIMARY KEY,
                side TEXT NOT NULL,
                source_kind TEXT NOT NULL,
                commit_status TEXT NOT NULL,
                source_digest TEXT NOT NULL,
                row_count INTEGER NOT NULL,
                valid_key_rows INTEGER NOT NULL,
                invalid_key_rows INTEGER NOT NULL,
                duplicate_group_count INTEGER NOT NULL,
                duplicate_row_count INTEGER NOT NULL,
                conversion_error_rows INTEGER NOT NULL,
                blocking_assertion_failures INTEGER NOT NULL,
                fields_json TEXT NOT NULL,
                state TEXT NOT NULL,
                created_at TEXT NOT NULL
            );
            CREATE TABLE snapshot_records (
                snapshot_id TEXT NOT NULL,
                ordinal INTEGER NOT NULL,
                key_token TEXT,
                key_valid INTEGER NOT NULL,
                key_error TEXT,
                canonical_json TEXT NOT NULL,
                raw_json TEXT NOT NULL,
                source_ref_json TEXT NOT NULL,
                PRIMARY KEY (snapshot_id, ordinal)
            );",
        )
        .unwrap();
        let source_ref = serde_json::to_string(&source(44, 45)).unwrap();
        conn.execute(
            "INSERT INTO snapshots VALUES (
                'snp_legacy', 'right', 'committed_import', 'committed', 'sha256:00',
                1, 1, 0, 0, 0, 0, 0, '[]', 'staged_ready', '2026-12-22T00:00:00Z'
            )",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO snapshot_records VALUES (
                'snp_legacy', 1, ?1, 1, NULL, '{\"sku\":{\"kind\":\"text\",\"value\":\"123\"},\"qty\":{\"kind\":\"integer\",\"value\":2}}',
                '{\"sku\":\"123\",\"qty\":\"2\"}', ?2
            )",
            rusqlite::params![sku_token("123"), source_ref],
        )
        .unwrap();
    }

    let store = SnapshotStore::open(&db).unwrap();
    let rows = store
        .find_records_by_key("snp_legacy", &sku_token("123"))
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].source_refs.len(), 1);
    assert_eq!(rows[0].source_refs[0].origin_row, Some(44));
    drop(store);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn csv_multiline_field_keeps_physical_span_and_does_not_relabel_next_record() {
    let dir = temp_dir("multiline");
    let csv = dir.join("multi.csv");
    fs::write(&csv, "sku,qty\n123,\"Tea,\nGreen\"\nP0001,Cup\n").unwrap();
    let map = BTreeMap::from([("sku".into(), "sku".into()), ("qty".into(), "qty".into())]);
    let compiled = compile_contract(&CompareContract {
        protocol: 1,
        input_mapping: map.clone(),
        left_mapping: map.clone(),
        right_mapping: map,
        fields: vec![
            FieldRuleSpec {
                canonical_name: "sku".into(),
                field_type: FieldType::Text,
                text_norm: TextNormalization::default(),
                decimal: None,
                date_format: None,
                null_markers: vec![],
            },
            FieldRuleSpec {
                canonical_name: "qty".into(),
                field_type: FieldType::Text,
                text_norm: TextNormalization::default(),
                decimal: None,
                date_format: None,
                null_markers: vec![],
            },
        ],
        business_keys: vec!["sku".into()],
        ignored_fields: vec![],
        allowed_changes: vec![],
        assertions: vec![],
        protected_target_fields: vec![],
    })
    .unwrap();

    let indexed = index_csv_input_keys(&csv, &compiled, &CsvReadOptions::default()).unwrap();
    assert_eq!(indexed.len(), 2);
    assert_eq!(
        (
            indexed[0].logical_row,
            indexed[0].physical_start_row,
            indexed[0].physical_end_row
        ),
        (1, 2, 3)
    );
    assert_eq!(
        (
            indexed[1].logical_row,
            indexed[1].physical_start_row,
            indexed[1].physical_end_row
        ),
        (2, 4, 4)
    );

    let db = dir.join("snapshots.sqlite");
    let mut store = SnapshotStore::open(&db).unwrap();
    let summary = store
        .ingest_external_file(
            SnapshotSide::Left,
            &csv,
            &compiled,
            &CsvReadOptions::default(),
            None,
        )
        .unwrap();
    let first = store
        .find_records_by_key(&summary.snapshot_id, &sku_token("123"))
        .unwrap();
    let second = store
        .find_records_by_key(&summary.snapshot_id, &sku_token("P0001"))
        .unwrap();
    assert_eq!(first[0].source_refs[0].physical_start_row, 2);
    assert_eq!(first[0].source_refs[0].physical_end_row, 3);
    assert_eq!(second[0].source_refs[0].logical_row, 2);
    assert_eq!(second[0].source_refs[0].physical_start_row, 4);
    assert_eq!(second[0].source_refs[0].physical_end_row, 4);
    drop(store);
    let _ = fs::remove_dir_all(&dir);
}
