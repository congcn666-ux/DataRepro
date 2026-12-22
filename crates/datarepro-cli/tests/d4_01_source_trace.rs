//! D4-01：S1 双导入后来源可追溯到原第 44、799 行。
use datarepro_core::canonical::{CanonicalValue, CompositeKey};
use datarepro_core::contract::FieldType;
use datarepro_core::rules::{
    compile_contract, CompareContract, DecimalSpec, FieldRuleSpec, IgnoredFieldRule, RoundingMode,
    TextNormalization,
};
use datarepro_core::source_trace::SourceConfidence;
use datarepro_core::tabular::CsvReadOptions;
use datarepro_infra::snapshot_store::{SnapshotSide, SnapshotStore};
use datarepro_infra::source_trace::{
    index_csv_input_keys, trace_stored_record, trace_stored_record_without_sources,
};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::SystemTime,
};

fn adapter_bin(name: &str) -> PathBuf {
    let mut path = PathBuf::from(env!("CARGO_BIN_EXE_datarepro"));
    path.set_file_name(if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    });
    path
}

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/synthetic/s1")
}

fn temp_root() -> PathBuf {
    let nonce = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("d4-01-{}-{nonce}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    dir
}

fn cli(root: &Path, user: &Path, args: &[&str], code: i32) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_datarepro"))
        .current_dir(root)
        .env("LOCALAPPDATA", user)
        .env("XDG_DATA_HOME", user)
        .args(args)
        .arg("--json")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(code), "{args:?} {out:?}");
    serde_json::from_slice(&out.stdout).unwrap()
}

fn s1_contract() -> CompareContract {
    let mut map = BTreeMap::new();
    for col in [
        "sku",
        "product_name",
        "qty",
        "unit_price",
        "amount",
        "updated_at",
    ] {
        map.insert(col.to_string(), col.to_string());
    }
    let field = |name: &str, field_type: FieldType, decimal: Option<DecimalSpec>| FieldRuleSpec {
        canonical_name: name.into(),
        field_type,
        text_norm: TextNormalization::default(),
        decimal,
        date_format: None,
        null_markers: vec![],
    };
    let decimal = Some(DecimalSpec {
        scale: 2,
        rounding: RoundingMode::HalfUp,
        abs_tolerance: None,
    });
    CompareContract {
        protocol: 1,
        input_mapping: map.clone(),
        left_mapping: map.clone(),
        right_mapping: map,
        fields: vec![
            field("sku", FieldType::Text, None),
            field("product_name", FieldType::Text, None),
            field("qty", FieldType::Integer, None),
            field("unit_price", FieldType::Decimal, decimal.clone()),
            field("amount", FieldType::Decimal, decimal),
            field("updated_at", FieldType::Text, None),
        ],
        business_keys: vec!["sku".into()],
        ignored_fields: vec![IgnoredFieldRule {
            field: "updated_at".into(),
            reason: "S1 同步时间戳允许忽略".into(),
        }],
        allowed_changes: vec![],
        assertions: vec![],
        protected_target_fields: vec![],
    }
}

fn write_s1_contract(path: &Path) {
    fs::write(path, serde_json::to_vec_pretty(&s1_contract()).unwrap()).unwrap();
}

fn register(root: &Path, user: &Path, alias: &str, exe: &str, build: &str) -> PathBuf {
    let body = cli(
        root,
        user,
        &[
            "adapter",
            "register",
            "--alias",
            alias,
            "--executable",
            exe,
            "--build-id",
            build,
            "--format",
            "csv",
            "--supports-reset",
            "--supports-trace",
        ],
        0,
    );
    let pin = root.join(format!("{alias}.json"));
    fs::write(
        &pin,
        serde_json::to_vec_pretty(&body["data"]["reference"]).unwrap(),
    )
    .unwrap();
    pin
}

fn restore_work_inputs(project: &Path, original: &Path) {
    #[cfg(windows)]
    {
        let work = project.join("work");
        if !work.is_dir() {
            return;
        }
        let perms = original.metadata().unwrap().permissions();
        for dir in fs::read_dir(work).unwrap().flatten() {
            let input = dir.path().join("input.csv");
            if input.is_file() {
                fs::set_permissions(&input, perms.clone()).unwrap();
            }
        }
    }
    #[cfg(not(windows))]
    let _ = (project, original);
}

fn sku_token(sku: &str) -> String {
    let mut fields = BTreeMap::new();
    fields.insert("sku".into(), CanonicalValue::Text(sku.into()));
    CompositeKey::build(&["sku".into()], &fields).unwrap().token
}

#[test]
fn s1_right_merged_key_traces_to_origin_rows_44_and_799() {
    let root = temp_root();
    let user = root.join("user");
    let dual = root.join("dual");
    fs::write(root.join("seed.dat"), b"fixed seed").unwrap();
    fs::copy(fixtures().join("s1_input.csv"), root.join("s1.csv")).unwrap();
    write_s1_contract(&root.join("contract.json"));

    cli(
        &root,
        &user,
        &[
            "project", "init", "--dir", "dual", "--name", "dual", "--mode", "dual",
        ],
        0,
    );
    let left = register(
        &root,
        &user,
        "sample-a",
        adapter_bin("datarepro-sample-adapter-a").to_str().unwrap(),
        &format!("datarepro-sample-adapter-a@{}", env!("CARGO_PKG_VERSION")),
    );
    let right = register(
        &root,
        &user,
        "sample-b",
        adapter_bin("datarepro-sample-adapter-b").to_str().unwrap(),
        &format!("datarepro-sample-adapter-b@{}", env!("CARGO_PKG_VERSION")),
    );
    let result = cli(
        &root,
        &user,
        &[
            "compare",
            "--project",
            "dual",
            "--input",
            "s1.csv",
            "--seed",
            "seed.dat",
            "--left-adapter",
            left.to_str().unwrap(),
            "--right-adapter",
            right.to_str().unwrap(),
            "--contract",
            "contract.json",
        ],
        1,
    );
    restore_work_inputs(&dual, &root.join("s1.csv"));
    let run_id = result["data"]["manifest"]["run_id"].as_str().unwrap();
    let compiled = compile_contract(&s1_contract()).unwrap();
    let inputs =
        index_csv_input_keys(&root.join("s1.csv"), &compiled, &CsvReadOptions::default()).unwrap();
    let key_123_rows: Vec<_> = inputs
        .iter()
        .filter(|row| row.key_token.as_deref() == Some(sku_token("123").as_str()))
        .map(|row| row.origin_row)
        .collect();
    let key_00123_rows: Vec<_> = inputs
        .iter()
        .filter(|row| row.key_token.as_deref() == Some(sku_token("00123").as_str()))
        .map(|row| row.origin_row)
        .collect();
    assert_eq!(key_123_rows, [Some(44)]);
    assert_eq!(key_00123_rows, [Some(799)]);

    let store =
        SnapshotStore::open(dual.join("runs").join(run_id).join("snapshots.sqlite")).unwrap();
    let right_snap = store
        .list_snapshots()
        .unwrap()
        .into_iter()
        .find(|s| s.side == SnapshotSide::Right)
        .unwrap();
    let merged = store
        .find_records_by_key(&right_snap.snapshot_id, &sku_token("123"))
        .unwrap();
    assert_eq!(merged.len(), 1);
    let direct = trace_stored_record(&merged[0], &inputs);
    assert_eq!(direct.confidence, SourceConfidence::Direct);
    let origins: Vec<_> = direct.sources.iter().map(|s| s.origin_row).collect();
    assert_eq!(origins, [Some(44), Some(799)]);
    assert_eq!(direct.sources[0].physical_start_row, 45);
    assert_eq!(direct.sources[1].physical_start_row, 800);

    let inferred = trace_stored_record_without_sources(&merged[0], &inputs);
    assert_eq!(inferred.confidence, SourceConfidence::Inferred);
    assert!(inferred.sources.is_empty());
    assert_eq!(
        inferred
            .inferred_inputs
            .iter()
            .map(|r| r.origin_row)
            .collect::<Vec<_>>(),
        [Some(44)]
    );

    let left_snap = store
        .list_snapshots()
        .unwrap()
        .into_iter()
        .find(|s| s.side == SnapshotSide::Left)
        .unwrap();
    let missing_on_right = store
        .find_records_by_key(&left_snap.snapshot_id, &sku_token("00123"))
        .unwrap();
    let left_direct = trace_stored_record(&missing_on_right[0], &inputs);
    assert_eq!(left_direct.confidence, SourceConfidence::Direct);
    assert_eq!(left_direct.sources[0].origin_row, Some(799));

    let unknown = trace_stored_record_without_sources(
        &datarepro_infra::snapshot_store::StoredSnapshotRecord {
            snapshot_id: right_snap.snapshot_id.clone(),
            ordinal: 1,
            key_token: Some(sku_token("no-such-sku")),
            key_valid: true,
            key_error: None,
            canonical_fields: BTreeMap::new(),
            raw_fields: BTreeMap::new(),
            source_ref: missing_on_right[0].source_ref.clone(),
            source_refs: vec![],
        },
        &inputs,
    );
    assert_eq!(unknown.confidence, SourceConfidence::Unknown);
    assert!(unknown.inferred_inputs.is_empty());

    println!(
        "d4-01 run={run_id} right={} origins=44,799 inferred=44 unknown=no-such-sku",
        right_snap.snapshot_id
    );
    let _ = fs::remove_dir_all(&root);
}
