//! D3-08 双版本 compare：S1 计数、模式互斥、失败侧不产生假缺失。
use datarepro_core::contract::FieldType;
use datarepro_core::rules::{
    CompareContract, DecimalSpec, FieldRuleSpec, IgnoredFieldRule, RoundingMode, TextNormalization,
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
    let dir = std::env::temp_dir().join(format!("d3-08-{}-{nonce}", std::process::id()));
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

fn write_s1_contract(path: &Path) {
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
    let contract = CompareContract {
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
    };
    fs::write(path, serde_json::to_vec_pretty(&contract).unwrap()).unwrap();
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

#[test]
fn e03_s1_dual_import_counts_and_snapshot_mutex() {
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
    cli(
        &root,
        &user,
        &[
            "project", "init", "--dir", "snap", "--name", "snap", "--mode", "snapshot",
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

    let mixed = cli(
        &root,
        &user,
        &[
            "compare",
            "--project",
            "dual",
            "--left",
            "s1.csv",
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
        2,
    );
    assert!(mixed["error"]["message"].as_str().unwrap().contains("互斥"));

    let wrong_mode = cli(
        &root,
        &user,
        &[
            "compare",
            "--project",
            "snap",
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
        2,
    );
    assert!(wrong_mode["error"]["message"]
        .as_str()
        .unwrap()
        .contains("快照项目"));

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
    let summary = &result["data"]["manifest"]["summary"];
    assert_eq!(summary["identical_keys"], 998);
    assert_eq!(summary["missing_keys"], 1);
    assert_eq!(summary["modified_keys"], 1);
    assert_eq!(result["data"]["manifest"]["mode"], "dual_import");
    assert_eq!(
        result["data"]["manifest"]["left_commit_status"],
        "committed"
    );
    assert_eq!(
        result["data"]["manifest"]["right_commit_status"],
        "committed"
    );
    let left_inv = result["data"]["manifest"]["left_invocation_id"]
        .as_str()
        .unwrap();
    let right_inv = result["data"]["manifest"]["right_invocation_id"]
        .as_str()
        .unwrap();
    assert_ne!(left_inv, right_inv);
    println!(
        "e03 run={} left={} right={} identical=998 missing=1 modified=1",
        result["data"]["manifest"]["run_id"].as_str().unwrap(),
        left_inv,
        right_inv
    );

    fs::copy(fixtures().join("s1_output_a.csv"), root.join("left.csv")).unwrap();
    fs::copy(fixtures().join("s1_output_b.csv"), root.join("right.csv")).unwrap();
    let offline = cli(
        &root,
        &user,
        &[
            "compare",
            "--project",
            "snap",
            "--left",
            "left.csv",
            "--right",
            "right.csv",
            "--contract",
            "contract.json",
        ],
        1,
    );
    assert_eq!(
        offline["data"]["manifest"]["summary"]["identical_keys"],
        998
    );
    assert_eq!(offline["data"]["manifest"]["summary"]["missing_keys"], 1);
    assert_eq!(offline["data"]["manifest"]["summary"]["modified_keys"], 1);
    let reduce = cli(
        &root,
        &user,
        &[
            "compare",
            "--project",
            "snap",
            "--left",
            "left.csv",
            "--right",
            "right.csv",
            "--contract",
            "contract.json",
            "--reduce",
        ],
        2,
    );
    let reduce_msg = reduce["error"]["message"].as_str().unwrap();
    assert!(
        reduce_msg.contains("约简") || reduce_msg.contains("重放") || reduce_msg.contains("导入")
    );
    println!("f05_t03 snapshot compare ok reduce_blocked");

    let bad_right = register(
        &root,
        &user,
        "sample-b-wrong",
        adapter_bin("datarepro-sample-adapter-b").to_str().unwrap(),
        "wrong-build",
    );
    let failed = cli(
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
            bad_right.to_str().unwrap(),
            "--contract",
            "contract.json",
        ],
        3,
    );
    assert_eq!(failed["data"]["manifest"]["status"], "failed");
    assert!(failed["data"]["manifest"]["summary"].is_null());
    assert_eq!(failed["data"]["manifest"]["total_diff_items"], 0);
    println!(
        "right_fail run={} no_false_missing",
        failed["data"]["manifest"]["run_id"].as_str().unwrap()
    );

    restore_work_inputs(&dual, &root.join("s1.csv"));
    let _ = fs::remove_dir_all(root);
}
