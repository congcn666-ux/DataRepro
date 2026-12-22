//! D4-14：S1 重放到精简表，S3 区分未知与未命中，缓存关闭后核对实测次数。
use datarepro_core::candidate_verdict::CandidateVerdictKind;
use datarepro_core::canonical::{CanonicalValue, CompositeKey};
use datarepro_core::contract::FieldType;
use datarepro_core::diff::DiffKind;
use datarepro_core::rules::{
    CompareContract, DecimalSpec, FieldRuleSpec, IgnoredFieldRule, RoundingMode, TextNormalization,
};
use datarepro_core::tabular::CsvReadOptions;
use datarepro_infra::candidate_rebuild::rebuild_csv_candidate;
use datarepro_infra::candidate_verdict::judge_run_target;
use datarepro_infra::diff_store::DiffStore;
use datarepro_infra::target_store::freeze_run_target;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::Mutex,
    time::SystemTime,
};

static ENV_LOCK: Mutex<()> = Mutex::new(());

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

fn temp_root(tag: &str) -> PathBuf {
    let nonce = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("d4-14-{tag}-{}-{nonce}", std::process::id()));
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
    serde_json::from_slice(&out.stdout).unwrap_or_else(|err| {
        panic!(
            "{args:?} JSON 解析失败: {err}; stdout={}; stderr={}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
    })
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

fn bind_user_dir(user: &Path) {
    std::env::set_var("LOCALAPPDATA", user);
    std::env::set_var("XDG_DATA_HOME", user);
}

fn install_s3(root: &Path, mode: &str, build: &str) -> PathBuf {
    let dir = root.join(format!("s3-{mode}"));
    fs::create_dir(&dir).unwrap();
    let exe = dir.join(if cfg!(windows) { "s3.exe" } else { "s3" });
    fs::copy(adapter_bin("datarepro-s3-adapter"), &exe).unwrap();
    fs::write(dir.join("s3.mode"), mode).unwrap();
    fs::write(dir.join("s3.build"), build).unwrap();
    exe
}

struct DualSetup {
    root: PathBuf,
    user: PathBuf,
    dual: PathBuf,
    left: PathBuf,
    right: PathBuf,
    run_id: String,
    missing_id: String,
    amount_id: String,
}

fn setup_s1(tag: &str) -> DualSetup {
    let root = temp_root(tag);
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
    DualSetup {
        root,
        user,
        dual,
        left,
        right,
        run_id,
        missing_id: missing.diff_id.clone(),
        amount_id: amount.diff_id.clone(),
    }
}

fn freeze(setup: &DualSetup) {
    cli(
        &setup.root,
        &setup.user,
        &[
            "target",
            "--project",
            "dual",
            "--run-id",
            &setup.run_id,
            "--diff-id",
            &setup.missing_id,
            "--diff-id",
            &setup.amount_id,
        ],
        0,
    );
}

fn reduce(setup: &DualSetup, work: &str, extra: &[&str], code: i32) -> Value {
    let mut args = vec![
        "reduce",
        "--project",
        "dual",
        "--run-id",
        &setup.run_id,
        "--input",
        "s1.csv",
        "--seed",
        "seed.dat",
        "--left-adapter",
        setup.left.to_str().unwrap(),
        "--right-adapter",
        setup.right.to_str().unwrap(),
        "--work-dir",
        work,
    ];
    args.extend_from_slice(extra);
    let body = cli(&setup.root, &setup.user, &args, code);
    restore_work_inputs(&setup.dual, &setup.root.join("s1.csv"));
    body
}

fn origin_rows(sample: &Path) -> Vec<u64> {
    let mut map_path = sample.as_os_str().to_os_string();
    map_path.push(".origin-map.json");
    let mapping: Vec<datarepro_infra::candidate_rebuild::CandidateRowMap> =
        serde_json::from_slice(&fs::read(PathBuf::from(map_path)).unwrap()).unwrap();
    mapping.iter().map(|row| row.origin_logical_row).collect()
}

#[test]
fn e06_s1_reduce_keeps_dual_rows_and_single_delete_misses() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let setup = setup_s1("e06");
    freeze(&setup);
    let success = reduce(&setup, "reduce-e06", &[], 0);
    assert_eq!(success["ok"], true);
    assert_eq!(success["data"]["row_count"], 2);
    assert_eq!(success["data"]["verification_status"], "verified");
    assert_eq!(success["data"]["origin_rows"], serde_json::json!([44, 799]));
    assert_eq!(success["data"]["minimality"], "confirmed");
    assert_eq!(success["data"]["stability"], "stable");
    let sample = PathBuf::from(success["data"]["sample_path"].as_str().unwrap());
    assert!(sample.is_file());
    assert_eq!(origin_rows(&sample), vec![44, 799]);

    bind_user_dir(&setup.user);
    let target = freeze_run_target(
        &setup.dual,
        &setup.run_id,
        &[setup.missing_id.clone(), setup.amount_id.clone()],
    )
    .unwrap();
    for (name, rows) in [("only-44", vec![44]), ("only-799", vec![799])] {
        let path = setup.root.join(format!("{name}.csv"));
        rebuild_csv_candidate(
            &setup.root.join("s1.csv"),
            &path,
            &rows,
            &CsvReadOptions::default(),
        )
        .unwrap();
        let compared_out = Command::new(env!("CARGO_BIN_EXE_datarepro"))
            .current_dir(&setup.root)
            .env("LOCALAPPDATA", &setup.user)
            .env("XDG_DATA_HOME", &setup.user)
            .args([
                "compare",
                "--project",
                "dual",
                "--input",
                path.file_name().unwrap().to_str().unwrap(),
                "--seed",
                "seed.dat",
                "--left-adapter",
                setup.left.to_str().unwrap(),
                "--right-adapter",
                setup.right.to_str().unwrap(),
                "--contract",
                "contract.json",
                "--json",
            ])
            .output()
            .unwrap();
        let compared_code = compared_out.status.code();
        assert!(
            compared_code == Some(0) || compared_code == Some(1),
            "{name} {compared_out:?}"
        );
        let compared: Value = serde_json::from_slice(&compared_out.stdout).unwrap();
        restore_work_inputs(&setup.dual, &path);
        let run_id = compared["data"]["manifest"]["run_id"].as_str().unwrap();
        let verdict = judge_run_target(&setup.dual, run_id, &target).unwrap();
        assert_eq!(verdict.kind, CandidateVerdictKind::Miss, "{name}");
    }

    let first = cli(
        &setup.root,
        &setup.user,
        &[
            "compare",
            "--project",
            "dual",
            "--input",
            sample.to_str().unwrap(),
            "--seed",
            "seed.dat",
            "--left-adapter",
            setup.left.to_str().unwrap(),
            "--right-adapter",
            setup.right.to_str().unwrap(),
            "--contract",
            "contract.json",
        ],
        1,
    );
    restore_work_inputs(&setup.dual, &sample);
    let second = cli(
        &setup.root,
        &setup.user,
        &[
            "compare",
            "--project",
            "dual",
            "--input",
            sample.to_str().unwrap(),
            "--seed",
            "seed.dat",
            "--left-adapter",
            setup.left.to_str().unwrap(),
            "--right-adapter",
            setup.right.to_str().unwrap(),
            "--contract",
            "contract.json",
        ],
        1,
    );
    restore_work_inputs(&setup.dual, &sample);
    let first_id = first["data"]["manifest"]["run_id"].as_str().unwrap();
    let second_id = second["data"]["manifest"]["run_id"].as_str().unwrap();
    assert_ne!(first_id, second_id);
    assert_eq!(
        judge_run_target(&setup.dual, first_id, &target)
            .unwrap()
            .kind,
        CandidateVerdictKind::Hit
    );
    assert_eq!(
        judge_run_target(&setup.dual, second_id, &target)
            .unwrap()
            .kind,
        CandidateVerdictKind::Hit
    );
    println!(
        "d4-14 e06 run={} sample={} replay={first_id}/{second_id}",
        success["data"]["run_id"].as_str().unwrap(),
        sample.display()
    );
    let _ = fs::remove_dir_all(&setup.root);
}

#[test]
fn cache_off_reports_counts_and_repeats_in_new_dir() {
    let first = setup_s1("cache-a");
    freeze(&first);
    let report_a = reduce(&first, "reduce-nocache-a", &["--no-cache"], 0);
    assert_eq!(report_a["data"]["cache_enabled"], false);
    assert_eq!(report_a["data"]["search_cache_hits"], 0);
    let judgments = report_a["data"]["search_judgments"].as_u64().unwrap();
    let launches = report_a["data"]["search_process_launches"]
        .as_u64()
        .unwrap();
    assert!(judgments > 0);
    assert_eq!(launches, judgments * 2);
    assert_eq!(
        report_a["data"]["origin_rows"],
        serde_json::json!([44, 799])
    );
    assert_eq!(report_a["data"]["verification_status"], "verified");
    let hits = report_a["data"]["verdict_hits"].as_u64().unwrap();
    let misses = report_a["data"]["verdict_misses"].as_u64().unwrap();
    let unknowns = report_a["data"]["verdict_unknowns"].as_u64().unwrap();
    assert_eq!(hits + misses + unknowns, judgments);
    assert_eq!(unknowns, 0);

    let second = setup_s1("cache-b");
    freeze(&second);
    let report_b = reduce(&second, "reduce-nocache-b", &["--no-cache"], 0);
    assert_eq!(report_b["data"]["search_cache_hits"], 0);
    assert_eq!(
        report_b["data"]["origin_rows"],
        serde_json::json!([44, 799])
    );
    assert_eq!(
        report_b["data"]["origin_rows"],
        report_a["data"]["origin_rows"]
    );
    println!(
        "d4-14 cache-off judgments={judgments} launches={launches} hits={hits} misses={misses} repeat={}",
        report_b["data"]["run_id"].as_str().unwrap()
    );
    let _ = fs::remove_dir_all(&first.root);
    let _ = fs::remove_dir_all(&second.root);
}

#[test]
fn partial_reduce_cannot_enter_verified_case() {
    let setup = setup_s1("partial");
    freeze(&setup);
    let partial = reduce(&setup, "reduce-partial", &["--max-candidates", "1"], 4);
    assert_eq!(partial["ok"], false);
    assert_ne!(partial["data"]["verification_status"], "verified");
    assert_eq!(partial["data"]["verification_status"], "budget_exhausted");
    assert!(partial["data"]["minimality"].is_null());
    let case = Command::new(env!("CARGO_BIN_EXE_datarepro"))
        .current_dir(&setup.root)
        .env("LOCALAPPDATA", &setup.user)
        .env("XDG_DATA_HOME", &setup.user)
        .args(["case", "--json"])
        .output()
        .unwrap();
    assert_eq!(case.status.code(), Some(2), "{case:?}");
    println!(
        "d4-14 partial status={} case_exit=2",
        partial["data"]["verification_status"]
    );
    let _ = fs::remove_dir_all(&setup.root);
}

#[test]
fn e08_unknown_faults_are_not_misses() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let setup = setup_s1("e08");
    freeze(&setup);
    bind_user_dir(&setup.user);
    let target = freeze_run_target(
        &setup.dual,
        &setup.run_id,
        &[setup.missing_id.clone(), setup.amount_id.clone()],
    )
    .unwrap();

    rebuild_csv_candidate(
        &setup.root.join("s1.csv"),
        &setup.root.join("header_only.csv"),
        &[],
        &CsvReadOptions::default(),
    )
    .unwrap();
    let empty = cli(
        &setup.root,
        &setup.user,
        &[
            "compare",
            "--project",
            "dual",
            "--input",
            "header_only.csv",
            "--seed",
            "seed.dat",
            "--left-adapter",
            setup.left.to_str().unwrap(),
            "--right-adapter",
            setup.right.to_str().unwrap(),
            "--contract",
            "contract.json",
        ],
        0,
    );
    restore_work_inputs(&setup.dual, &setup.root.join("header_only.csv"));
    let miss = judge_run_target(
        &setup.dual,
        empty["data"]["manifest"]["run_id"].as_str().unwrap(),
        &target,
    )
    .unwrap();
    assert_eq!(miss.kind, CandidateVerdictKind::Miss);

    for (mode, timeout, code) in [
        ("timeout", Some("1500"), 4),
        ("truncate", None, 3),
        ("uncommitted", None, 3),
    ] {
        let build = format!("s3-{mode}@0.1.0");
        let exe = install_s3(&setup.root, mode, &build);
        let pin = register(
            &setup.root,
            &setup.user,
            &format!("s3-{mode}"),
            exe.to_str().unwrap(),
            &build,
        );
        let mut args = vec![
            "compare",
            "--project",
            "dual",
            "--input",
            "s1.csv",
            "--seed",
            "seed.dat",
            "--left-adapter",
            setup.left.to_str().unwrap(),
            "--right-adapter",
            pin.to_str().unwrap(),
            "--contract",
            "contract.json",
        ];
        if let Some(timeout) = timeout {
            args.push("--timeout-ms");
            args.push(timeout);
        }
        let failed = cli(&setup.root, &setup.user, &args, code);
        restore_work_inputs(&setup.dual, &setup.root.join("s1.csv"));
        let run_id = failed["data"]["manifest"]["run_id"].as_str().unwrap();
        let unknown = judge_run_target(&setup.dual, run_id, &target).unwrap();
        assert_eq!(unknown.kind, CandidateVerdictKind::Unknown, "{mode}");
        assert_ne!(unknown.kind, miss.kind);
        println!("d4-14 e08 {mode}={run_id} unknown");
    }

    let drift_build = "s3-drift@0.1.0";
    let drift_exe = install_s3(&setup.root, "drift", drift_build);
    let drift_pin = register(
        &setup.root,
        &setup.user,
        "s3-drift",
        drift_exe.to_str().unwrap(),
        drift_build,
    );
    let first = cli(
        &setup.root,
        &setup.user,
        &[
            "compare",
            "--project",
            "dual",
            "--input",
            "s1.csv",
            "--seed",
            "seed.dat",
            "--left-adapter",
            setup.left.to_str().unwrap(),
            "--right-adapter",
            drift_pin.to_str().unwrap(),
            "--contract",
            "contract.json",
        ],
        1,
    );
    restore_work_inputs(&setup.dual, &setup.root.join("s1.csv"));
    let first_id = first["data"]["manifest"]["run_id"]
        .as_str()
        .unwrap()
        .to_string();
    let first_verdict = judge_run_target(&setup.dual, &first_id, &target).unwrap();
    assert_eq!(first_verdict.kind, CandidateVerdictKind::Hit);

    let second = cli(
        &setup.root,
        &setup.user,
        &[
            "compare",
            "--project",
            "dual",
            "--input",
            "s1.csv",
            "--seed",
            "seed.dat",
            "--left-adapter",
            setup.left.to_str().unwrap(),
            "--right-adapter",
            drift_pin.to_str().unwrap(),
            "--contract",
            "contract.json",
        ],
        0,
    );
    restore_work_inputs(&setup.dual, &setup.root.join("s1.csv"));
    let second_id = second["data"]["manifest"]["run_id"].as_str().unwrap();
    let second_verdict = judge_run_target(&setup.dual, second_id, &target).unwrap();
    assert_eq!(second_verdict.kind, CandidateVerdictKind::Miss);
    assert_ne!(first_verdict.kind, second_verdict.kind);

    let drift_target = cli(
        &setup.root,
        &setup.user,
        &[
            "target",
            "--project",
            "dual",
            "--run-id",
            &first_id,
            "--diff-id",
            &setup.missing_id,
            "--diff-id",
            &setup.amount_id,
        ],
        0,
    );
    assert_eq!(
        drift_target["data"]["conditions"].as_array().unwrap().len(),
        2
    );
    let reduced = cli(
        &setup.root,
        &setup.user,
        &[
            "reduce",
            "--project",
            "dual",
            "--run-id",
            &first_id,
            "--input",
            "s1.csv",
            "--seed",
            "seed.dat",
            "--left-adapter",
            setup.left.to_str().unwrap(),
            "--right-adapter",
            drift_pin.to_str().unwrap(),
            "--work-dir",
            "reduce-drift",
        ],
        3,
    );
    restore_work_inputs(&setup.dual, &setup.root.join("s1.csv"));
    assert_eq!(reduced["ok"], false);
    let drift_summary = reduced["summary"].as_str().unwrap_or("");
    assert!(
        drift_summary.contains("基线")
            || drift_summary.contains("漂移")
            || drift_summary.contains("搜索"),
        "{drift_summary}"
    );
    println!("d4-14 e08 drift first={first_id} second={second_id} reduce_exit=3");
    let _ = fs::remove_dir_all(&setup.root);
}
