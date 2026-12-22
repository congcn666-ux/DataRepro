//! D3-09 status/cancel：查询终态、失败侧，并跨进程取消活动运行。
use datarepro_core::contract::FieldType;
use datarepro_core::rules::{
    CompareContract, DecimalSpec, FieldRuleSpec, IgnoredFieldRule, RoundingMode, TextNormalization,
};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant, SystemTime},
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

fn temp_root(tag: &str) -> PathBuf {
    let nonce = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("d3-09-{tag}-{}-{nonce}", std::process::id()));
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
fn status_reports_terminal_sides_and_rejects_foreign_run() {
    let root = temp_root("status");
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
            "project", "init", "--dir", "other", "--name", "other", "--mode", "dual",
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

    let ok = cli(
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
    let run_id = ok["data"]["manifest"]["run_id"]
        .as_str()
        .unwrap()
        .to_string();
    let status = cli(
        &root,
        &user,
        &["status", "--project", "dual", "--run-id", &run_id],
        0,
    );
    assert_eq!(status["data"]["run_id"], run_id);
    assert_eq!(status["data"]["status"], "completed");
    assert_eq!(status["data"]["terminal"], true);
    assert_eq!(status["data"]["left_accepted"], true);
    assert_eq!(status["data"]["right_accepted"], true);
    assert_eq!(status["data"]["failed_sides"].as_array().unwrap().len(), 0);
    println!(
        "status ok run={} left={} right={}",
        run_id,
        status["data"]["left_invocation_id"].as_str().unwrap(),
        status["data"]["right_invocation_id"].as_str().unwrap()
    );

    let foreign = cli(
        &root,
        &user,
        &["status", "--project", "other", "--run-id", &run_id],
        2,
    );
    assert!(foreign["error"]["message"]
        .as_str()
        .unwrap()
        .contains("本项目没有该任务"));

    let missing = cli(
        &root,
        &user,
        &[
            "status",
            "--project",
            "dual",
            "--run-id",
            "run_does_not_exist",
        ],
        2,
    );
    assert!(missing["error"]["message"]
        .as_str()
        .unwrap()
        .contains("本项目没有该任务"));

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
    let fail_id = failed["data"]["manifest"]["run_id"]
        .as_str()
        .unwrap()
        .to_string();
    let fail_status = cli(
        &root,
        &user,
        &["status", "--project", "dual", "--run-id", &fail_id],
        0,
    );
    assert_eq!(fail_status["data"]["status"], "failed");
    assert_eq!(fail_status["data"]["terminal"], true);
    assert_eq!(fail_status["data"]["left_accepted"], true);
    assert_eq!(fail_status["data"]["right_accepted"], false);
    let sides = fail_status["data"]["failed_sides"].as_array().unwrap();
    assert!(sides.iter().any(|v| v.as_str() == Some("right")));
    assert!(!sides.iter().any(|v| v.as_str() == Some("left")));
    let unexecuted = fail_status["data"]["unexecuted_steps"].as_array().unwrap();
    assert!(unexecuted
        .iter()
        .any(|v| v.as_str() == Some("snapshot_diff_merge")));
    println!(
        "status fail run={} failed_sides={:?} left_accepted=true right_accepted=false",
        fail_id, sides
    );

    let recancel_ok = cli(
        &root,
        &user,
        &["cancel", "--project", "dual", "--run-id", &run_id],
        0,
    );
    assert_eq!(recancel_ok["data"]["unchanged"], true);
    assert_eq!(recancel_ok["data"]["accepted"], false);
    assert_eq!(recancel_ok["data"]["status"], "completed");
    let recancel_ok_again = cli(
        &root,
        &user,
        &["cancel", "--project", "dual", "--run-id", &run_id],
        0,
    );
    assert_eq!(recancel_ok_again["data"]["status"], "completed");
    assert_eq!(recancel_ok_again["data"]["unchanged"], true);

    let recancel_fail = cli(
        &root,
        &user,
        &["cancel", "--project", "dual", "--run-id", &fail_id],
        0,
    );
    assert_eq!(recancel_fail["data"]["unchanged"], true);
    assert_eq!(recancel_fail["data"]["status"], "failed");
    let still_failed = cli(
        &root,
        &user,
        &["status", "--project", "dual", "--run-id", &fail_id],
        0,
    );
    assert_eq!(still_failed["data"]["status"], "failed");

    let foreign_cancel = cli(
        &root,
        &user,
        &["cancel", "--project", "other", "--run-id", &run_id],
        2,
    );
    assert!(foreign_cancel["error"]["message"]
        .as_str()
        .unwrap()
        .contains("本项目没有该任务"));
    println!("terminal recancel kept completed/failed; foreign cancel rejected");

    restore_work_inputs(&dual, &root.join("s1.csv"));
    let _ = fs::remove_dir_all(root);
}

fn install_s3(root: &Path, mode: &str) -> PathBuf {
    let dir = root.join(format!("s3-{mode}"));
    fs::create_dir(&dir).unwrap();
    let exe = dir.join(if cfg!(windows) { "s3.exe" } else { "s3" });
    fs::copy(adapter_bin("datarepro-s3-adapter"), &exe).unwrap();
    fs::write(dir.join("s3.mode"), mode).unwrap();
    exe
}

fn wait_run_id(project: &Path) -> String {
    let start = Instant::now();
    loop {
        if let Ok(entries) = fs::read_dir(project.join("runs")) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.starts_with("run_") {
                    return name;
                }
            }
        }
        if start.elapsed() > Duration::from_secs(15) {
            panic!("等待运行目录超时");
        }
        thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn cross_process_cancel_stops_running_compare() {
    let root = temp_root("cancel");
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
    let s3 = install_s3(&root, "timeout");
    let right = register(
        &root,
        &user,
        "s3-timeout",
        s3.to_str().unwrap(),
        "s3-timeout@0.1.0",
    );

    let mut child = Command::new(env!("CARGO_BIN_EXE_datarepro"))
        .current_dir(&root)
        .env("LOCALAPPDATA", &user)
        .env("XDG_DATA_HOME", &user)
        .args([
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
            "--timeout-ms",
            "20000",
            "--json",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    let run_id = wait_run_id(&dual);
    let wait_right = Instant::now();
    loop {
        let started = fs::read_dir(dual.join("work"))
            .map(|entries| {
                entries
                    .flatten()
                    .filter(|e| e.file_name().to_string_lossy().starts_with("inv_"))
                    .count()
            })
            .unwrap_or(0);
        if started >= 2 {
            break;
        }
        if wait_right.elapsed() > Duration::from_secs(15) {
            let _ = child.kill();
            panic!("等待右侧导入启动超时");
        }
        thread::sleep(Duration::from_millis(50));
    }

    let cancel = cli(
        &root,
        &user,
        &["cancel", "--project", "dual", "--run-id", &run_id],
        0,
    );
    assert_eq!(cancel["data"]["accepted"], true);
    let cancel_again = cli(
        &root,
        &user,
        &["cancel", "--project", "dual", "--run-id", &run_id],
        0,
    );
    assert_eq!(cancel_again["data"]["accepted"], false);

    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(4), "{out:?}");
    let body: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(body["data"]["manifest"]["status"], "cancelled");
    assert!(body["data"]["manifest"]["summary"].is_null());
    assert_eq!(body["data"]["manifest"]["total_diff_items"], 0);

    let status = cli(
        &root,
        &user,
        &["status", "--project", "dual", "--run-id", &run_id],
        0,
    );
    assert_eq!(status["data"]["status"], "cancelled");
    assert_eq!(status["data"]["terminal"], true);
    assert_eq!(status["data"]["right_accepted"], false);
    assert!(!dual
        .join("runs")
        .join(&run_id)
        .join("cancel.request")
        .is_file());
    let recancel = cli(
        &root,
        &user,
        &["cancel", "--project", "dual", "--run-id", &run_id],
        0,
    );
    assert_eq!(recancel["data"]["unchanged"], true);
    assert_eq!(recancel["data"]["status"], "cancelled");
    println!(
        "cancel run={} left_accepted={} failed_sides={:?}",
        run_id, status["data"]["left_accepted"], status["data"]["failed_sides"]
    );

    restore_work_inputs(&dual, &root.join("s1.csv"));
    let _ = fs::remove_dir_all(root);
}

fn assert_e05_failure_report(root: &Path, user: &Path, run_id: &str, name: &str) {
    let out_dir = root.join(format!("report-{name}"));
    fs::create_dir(&out_dir).unwrap();
    cli(
        root,
        user,
        &[
            "report",
            "--project",
            "dual",
            "--run-id",
            run_id,
            "--out-dir",
            out_dir.to_str().unwrap(),
            "--name",
            name,
            "--format",
            "json",
        ],
        0,
    );
    let report: Value =
        serde_json::from_slice(&fs::read(out_dir.join(format!("{name}.json"))).unwrap()).unwrap();
    assert!(report["summary"].is_null());
    assert_eq!(report["read_scope"]["left_row_count"], 1000);
    assert!(report["read_scope"]["right_row_count"].is_null());
    assert_eq!(report["preview_items"].as_array().unwrap().len(), 0);
    assert_eq!(report["truncation"]["total_diff_items"], 0);
    let diags = report["diagnostics"].as_array().unwrap();
    assert!(diags.iter().any(|d| d["side"] == "right"));
    assert!(!diags.iter().any(|d| d["side"] == "left"));
    assert!(report["unexecuted_steps"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v.as_str() == Some("snapshot_diff_merge")));
    assert!(report["limitations"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v.as_str().unwrap().contains("未执行双快照差异归并")));
}

#[test]
fn e05_s3_timeout_and_truncate_do_not_invent_missing_rows() {
    let root = temp_root("e05");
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

    let timeout_exe = install_s3(&root, "timeout");
    let timeout_pin = register(
        &root,
        &user,
        "s3-timeout",
        timeout_exe.to_str().unwrap(),
        "s3-timeout@0.1.0",
    );
    let timed = cli(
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
            timeout_pin.to_str().unwrap(),
            "--contract",
            "contract.json",
            "--timeout-ms",
            "1500",
        ],
        4,
    );
    let timeout_run = timed["data"]["manifest"]["run_id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(timed["data"]["manifest"]["status"], "failed");
    assert!(timed["data"]["manifest"]["summary"].is_null());
    assert_eq!(timed["data"]["manifest"]["total_diff_items"], 0);
    assert_eq!(timed["data"]["manifest"]["left_commit_status"], "committed");
    assert_e05_failure_report(&root, &user, &timeout_run, "e05_timeout");
    println!("e05 timeout run={timeout_run} exit=4 no_false_missing");

    let truncate_exe = install_s3(&root, "truncate");
    let truncate_pin = register(
        &root,
        &user,
        "s3-truncate",
        truncate_exe.to_str().unwrap(),
        "s3-truncate@0.1.0",
    );
    let truncated = cli(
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
            truncate_pin.to_str().unwrap(),
            "--contract",
            "contract.json",
        ],
        3,
    );
    let truncate_run = truncated["data"]["manifest"]["run_id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(truncated["data"]["manifest"]["status"], "failed");
    assert!(truncated["data"]["manifest"]["summary"].is_null());
    assert_eq!(truncated["data"]["manifest"]["total_diff_items"], 0);
    assert_e05_failure_report(&root, &user, &truncate_run, "e05_truncate");
    println!("e05 truncate run={truncate_run} exit=3 no_false_missing");

    restore_work_inputs(&dual, &root.join("s1.csv"));
    let _ = fs::remove_dir_all(root);
}
