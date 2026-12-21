use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use datarepro_core::canonical::{CanonicalValue, CompositeKey};
use datarepro_core::contract::{CommitStatus, FieldType, SnapshotSourceKind};
use datarepro_core::rules::{compile_contract, CompareContract, FieldRuleSpec, TextNormalization};
use datarepro_core::tabular::CsvReadOptions;
use datarepro_infra::snapshot_store::{
    SnapshotIngestError, SnapshotSide, SnapshotState, SnapshotStore,
};

fn simple_contract() -> datarepro_core::rules::CompiledContract {
    let mut map = BTreeMap::new();
    map.insert("sku".into(), "sku".into());
    map.insert("qty".into(), "qty".into());
    let contract = CompareContract {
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
    };
    compile_contract(&contract).unwrap()
}

fn temp_dir(label: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("datarepro_d2_01_{}_{}", label, std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

/// 验收用例 F07-T01：2 条同键记录 → 全部保留在库中，业务键非唯一索引不覆盖，上报 1 组重复且标注提交未经验证。
#[test]
fn f07_t01_duplicate_key_rows_are_all_retained_and_cross_connection_visible() {
    let dir = temp_dir("f07_t01");
    let csv = dir.join("dup.csv");
    fs::write(&csv, "sku,qty\n00123,10\n00123,25\n123,5\n").unwrap();

    let db_path = dir.join("snapshots.sqlite");
    let compiled = simple_contract();
    let mut store = SnapshotStore::open(&db_path).unwrap();

    let summary = store
        .ingest_external_file(
            SnapshotSide::Left,
            &csv,
            &compiled,
            &CsvReadOptions::default(),
            None,
        )
        .expect("ingest duplicate csv");

    assert_eq!(summary.source_kind, SnapshotSourceKind::ExternalExport);
    assert_eq!(summary.commit_status, CommitStatus::Unverified);
    assert_eq!(summary.state, SnapshotState::StagedReady);
    assert_eq!(summary.row_count, 3);
    assert_eq!(summary.valid_key_rows, 3);
    assert_eq!(summary.duplicate_group_count, 1);
    assert_eq!(summary.duplicate_row_count, 2);

    // 独立新连接重新打开核对跨连接可见性与两条重复记录均完整保留
    drop(store);
    let reader = SnapshotStore::open(&db_path).unwrap();
    assert_eq!(reader.count_records(&summary.snapshot_id).unwrap(), 3);

    let mut kf = BTreeMap::new();
    kf.insert("sku".into(), CanonicalValue::Text("00123".into()));
    let key = CompositeKey::build(&["sku".into()], &kf).unwrap();
    let dup_rows = reader
        .find_records_by_key(&summary.snapshot_id, &key.token)
        .unwrap();
    assert_eq!(dup_rows.len(), 2);
    assert_eq!(dup_rows[0].ordinal, 1);
    assert_eq!(
        dup_rows[0].raw_fields.get("qty").map(String::as_str),
        Some("10")
    );
    assert_eq!(dup_rows[1].ordinal, 2);
    assert_eq!(
        dup_rows[1].raw_fields.get("qty").map(String::as_str),
        Some("25")
    );

    drop(reader);
    let _ = fs::remove_dir_all(&dir);
}

/// 验收用例 F07-T03：有表头无记录 → 有效空表快照（row_count=0）；0 字节空文件 → 输入不适用拒绝；
/// 且写入中途注入异常时事务完整回滚不留半成品。
#[test]
fn f07_t03_header_only_is_valid_empty_snapshot_while_empty_file_and_mid_abort_are_rejected() {
    let dir = temp_dir("f07_t03");
    let header_only = dir.join("header_only.csv");
    fs::write(&header_only, "sku,qty\n").unwrap();

    let empty_file = dir.join("empty.csv");
    fs::write(&empty_file, "").unwrap();

    let multi_rows = dir.join("multi.csv");
    fs::write(&multi_rows, "sku,qty\nA,1\nB,2\nC,3\n").unwrap();

    let db_path = dir.join("snapshots.sqlite");
    let compiled = simple_contract();
    let mut store = SnapshotStore::open(&db_path).unwrap();

    // 1. 有表头无数据行 -> 有效空表
    let empty_snap = store
        .ingest_external_file(
            SnapshotSide::Left,
            &header_only,
            &compiled,
            &CsvReadOptions::default(),
            None,
        )
        .expect("header-only csv must yield valid empty snapshot");
    assert_eq!(empty_snap.row_count, 0);
    assert_eq!(store.count_records(&empty_snap.snapshot_id).unwrap(), 0);

    // 2. 0 字节空文件 -> 拒绝，不得伪装零行
    let err = store
        .ingest_external_file(
            SnapshotSide::Right,
            &empty_file,
            &compiled,
            &CsvReadOptions::default(),
            None,
        )
        .expect_err("0-byte file must fail");
    assert!(matches!(err, SnapshotIngestError::InvalidInput(_)));

    // 3. 写入中途注入异常 -> 事务回滚，快照数保持 1，不留脏数据
    let abort_err = store
        .ingest_external_file(
            SnapshotSide::Right,
            &multi_rows,
            &compiled,
            &CsvReadOptions::default(),
            Some(2),
        )
        .expect_err("injected failure must abort");
    assert!(matches!(abort_err, SnapshotIngestError::ExecutionFailed(_)));
    assert_eq!(store.list_snapshots().unwrap().len(), 1);

    drop(store);
    let _ = fs::remove_dir_all(&dir);
}
