//! D4-11：公开目标选择、reduce、机器模式与事件模式。
use datarepro_core::canonical::{CanonicalValue, CompositeKey};
use datarepro_core::contract::FieldType;
use datarepro_core::diff::DiffKind;
use datarepro_core::reduce_events::event_stream_has_terminal;
use datarepro_core::rules::{
    CompareContract, DecimalSpec, FieldRuleSpec, IgnoredFieldRule, RoundingMode, TextNormalization,
};
use datarepro_infra::diff_store::DiffStore;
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
    let dir = std::env::temp_dir().join(format!("d4-11-{}-{nonce}", std::process::id()));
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
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert_eq!(stdout.lines().count(), 1, "{stdout}");
    serde_json::from_str(stdout.trim()).unwrap()
}

fn cli_raw(root: &Path, user: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_datarepro"))
        .current_dir(root)
        .env("LOCALAPPDATA", user)
        .env("XDG_DATA_HOME", user)
        .args(args)
        .output()
        .unwrap()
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

fn sku_token(sku: &str) -> String {
    let mut fields = BTreeMap::new();
    fields.insert("sku".into(), CanonicalValue::Text(sku.into()));
    CompositeKey::build(&["sku".into()], &fields).unwrap().token
}

#[test]
fn public_reduce_json_events_budget_and_snapshot_reject() {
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
    let baseline = cli(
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
    let run_id = baseline["data"]["manifest"]["run_id"]
        .as_str()
        .unwrap()
        .to_string();
    let diffs = DiffStore::open(dual.join("runs").join(&run_id).join("diffs.sqlite"))
        .unwrap()
        .list_all_diff_items(&run_id)
        .unwrap();
    let missing = diffs
        .iter()
        .find(|item| item.kind == DiffKind::Missing && item.key_token == sku_token("00123"))
        .unwrap();
    let amount = diffs
        .iter()
        .find(|item| {
            item.kind == DiffKind::Modified
                && item.key_token == sku_token("123")
                && item.field.as_deref() == Some("amount")
        })
        .unwrap();

    let target = cli(
        &root,
        &user,
        &[
            "target",
            "--project",
            "dual",
            "--run-id",
            &run_id,
            "--diff-id",
            &missing.diff_id,
            "--diff-id",
            &amount.diff_id,
        ],
        0,
    );
    assert_eq!(target["data"]["conditions"].as_array().unwrap().len(), 2);

    cli(
        &root,
        &user,
        &[
            "project", "init", "--dir", "snap", "--name", "snap", "--mode", "snapshot",
        ],
        0,
    );
    fs::copy(fixtures().join("s1_output_a.csv"), root.join("left.csv")).unwrap();
    fs::copy(fixtures().join("s1_output_b.csv"), root.join("right.csv")).unwrap();
    let snap = cli(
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
    let snap_run = snap["data"]["manifest"]["run_id"].as_str().unwrap();
    let rejected = cli(
        &root,
        &user,
        &[
            "reduce",
            "--project",
            "snap",
            "--run-id",
            snap_run,
            "--input",
            "s1.csv",
            "--seed",
            "seed.dat",
            "--left-adapter",
            left.to_str().unwrap(),
            "--right-adapter",
            right.to_str().unwrap(),
        ],
        2,
    );
    let reject_msg = rejected["summary"].as_str().unwrap();
    assert!(
        reject_msg.contains("重放") || reject_msg.contains("快照"),
        "{reject_msg}"
    );

    let budgeted = cli_raw(
        &root,
        &user,
        &[
            "reduce",
            "--project",
            "dual",
            "--run-id",
            &run_id,
            "--input",
            "s1.csv",
            "--seed",
            "seed.dat",
            "--left-adapter",
            left.to_str().unwrap(),
            "--right-adapter",
            right.to_str().unwrap(),
            "--max-candidates",
            "1",
            "--work-dir",
            "reduce-budget",
            "--events",
        ],
    );
    restore_work_inputs(&dual, &root.join("s1.csv"));
    assert_eq!(budgeted.status.code(), Some(4), "{budgeted:?}");
    let event_stdout = String::from_utf8(budgeted.stdout.clone()).unwrap();
    let event_lines: Vec<&str> = event_stdout.lines().collect();
    assert!(event_stream_has_terminal(&event_lines));
    let first: Value = serde_json::from_str(event_lines[0]).unwrap();
    let last: Value = serde_json::from_str(event_lines.last().unwrap()).unwrap();
    assert_eq!(first["seq"], 1);
    assert!(first["run_id"].as_str().unwrap().starts_with("run_reduce_"));
    assert_eq!(last["event"], "terminal");
    assert_eq!(last["payload"]["exit_code"], 4);
    assert_eq!(last["payload"]["ok"], false);
    let truncated: Vec<&str> = event_lines[..event_lines.len() - 1].to_vec();
    assert!(!event_stream_has_terminal(&truncated));

    let success = cli(
        &root,
        &user,
        &[
            "reduce",
            "--project",
            "dual",
            "--run-id",
            &run_id,
            "--input",
            "s1.csv",
            "--seed",
            "seed.dat",
            "--left-adapter",
            left.to_str().unwrap(),
            "--right-adapter",
            right.to_str().unwrap(),
            "--work-dir",
            "reduce-full",
        ],
        0,
    );
    restore_work_inputs(&dual, &root.join("s1.csv"));
    assert_eq!(success["ok"], true);
    assert_eq!(success["data"]["row_count"], 2);
    assert_eq!(success["data"]["verification_status"], "verified");
    let sample = success["data"]["sample_path"].as_str().unwrap();
    assert!(Path::new(sample).is_file(), "{sample}");
    assert!(
        Path::new(sample).starts_with(&root) || sample.contains("reduce-full"),
        "{sample}"
    );
    println!(
        "d4-11 run={} rows={} sample={} budget_exit=4 events={}",
        success["data"]["run_id"].as_str().unwrap(),
        success["data"]["row_count"],
        sample,
        event_lines.len()
    );
    let _ = fs::remove_dir_all(&root);
}
