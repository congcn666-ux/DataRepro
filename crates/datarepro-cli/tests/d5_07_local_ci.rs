//! D5-07：隔离目录串联合成样例命令，覆盖成功、故障 B、坏配置和丢失终态。
use datarepro_core::canonical::{CanonicalValue, CompositeKey};
use datarepro_core::case_expect::{s1_required_positives, BaselineConfirmation};
use datarepro_core::contract::FieldType;
use datarepro_core::diff::DiffKind;
use datarepro_core::reduce_events::event_stream_has_terminal;
use datarepro_core::rules::{
    CompareContract, DecimalSpec, FieldRuleSpec, IgnoredFieldRule, RoundingMode, TextNormalization,
};
use datarepro_infra::case_expect::{
    extract_and_freeze_case_expectation, ExtractCaseExpectationRequest,
};
use datarepro_infra::case_pack::{write_case_pack, WriteCasePackRequest};
use datarepro_infra::diff_store::DiffStore;
use datarepro_infra::dual_compare::load_adapter_ref;
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::Mutex,
    time::SystemTime,
};

static ENV_LOCK: Mutex<()> = Mutex::new(());
const CANARY: &str = "CI_CANARY_MARKER_D507";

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
    let dir = std::env::temp_dir().join(format!("d5-07-{tag}-{}-{nonce}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    dir
}

fn cli_raw(root: &Path, user: &Path, args: &[&str]) -> (i32, Value, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_datarepro"))
        .current_dir(root)
        .env("LOCALAPPDATA", user)
        .env("XDG_DATA_HOME", user)
        .args(args)
        .arg("--json")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    let body = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    (out.status.code().unwrap_or(-1), body, stdout, stderr)
}

fn cli(root: &Path, user: &Path, args: &[&str], code: i32) -> Value {
    let (actual, body, stdout, stderr) = cli_raw(root, user, args);
    assert_eq!(actual, code, "{args:?} stdout={stdout} stderr={stderr}");
    body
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

fn artifact_dir(root: &Path) -> PathBuf {
    if let Ok(dir) = std::env::var("DATAREPRO_CI_ARTIFACT_DIR") {
        let path = PathBuf::from(dir);
        fs::create_dir_all(&path).unwrap();
        path
    } else {
        let path = root.join("ci-artifacts");
        fs::create_dir_all(&path).unwrap();
        path
    }
}

fn publish_masked_report(dir: &Path, root: &Path, artifacts: &Path) {
    let mut checked = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        assert!(path.is_file());
        let text = fs::read_to_string(&path).unwrap();
        for forbidden in [CANARY, "00123", "Product-0001"] {
            assert!(
                !text.contains(forbidden),
                "遮盖报告泄露测试标记 {forbidden}: {}",
                path.display()
            );
        }
        let root_text = root.to_string_lossy();
        assert!(
            !text.contains(root_text.as_ref())
                && !text.contains(&root_text.replace('\\', "\\\\"))
                && !text.contains(&root_text.replace('\\', "/")),
            "遮盖报告泄露隔离目录绝对路径: {}",
            path.display()
        );
        checked.push((path, text));
    }
    assert!(!checked.is_empty(), "未找到可扫描的遮盖报告");
    let destination = artifacts.join(dir.file_name().unwrap());
    fs::create_dir(&destination).unwrap();
    for (path, text) in checked {
        fs::write(destination.join(path.file_name().unwrap()), text).unwrap();
    }
}

#[test]
fn unsafe_report_never_enters_upload_directory() {
    let root = temp_root("unsafe");
    let reports = root.join("reports");
    let output = root.join("output");
    fs::create_dir(&reports).unwrap();
    fs::create_dir(&output).unwrap();
    fs::write(reports.join("clean.html"), "masked").unwrap();
    for leak in [CANARY.to_owned(), serde_json::to_string(&root).unwrap()] {
        fs::write(reports.join("unsafe.json"), leak).unwrap();
        assert!(std::panic::catch_unwind(|| {
            publish_masked_report(&reports, &root, &output);
        })
        .is_err());
        assert_eq!(fs::read_dir(&output).unwrap().count(), 0);
    }
    fs::remove_dir_all(root).unwrap();
}

fn write_canary_s1(dst: &Path) {
    let src = fs::read_to_string(fixtures().join("s1_input.csv")).unwrap();
    let marked = src.replacen("Product-0001", CANARY, 1);
    assert!(marked.contains(CANARY));
    fs::write(dst, marked).unwrap();
}

#[test]
fn local_ci_success_fault_b_bad_config_and_lost_terminal() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let root = temp_root("engine");
    let user = root.join("user");
    let dual = root.join("dual");
    let artifacts = artifact_dir(&root);
    fs::write(root.join("seed.dat"), b"fixed seed").unwrap();
    write_canary_s1(&root.join("s1.csv"));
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
    let candidate = register(
        &root,
        &user,
        "sample-c",
        adapter_bin("datarepro-sample-adapter-c").to_str().unwrap(),
        &format!("datarepro-sample-adapter-c@{}", env!("CARGO_PKG_VERSION")),
    );

    fs::write(root.join("bad-contract.json"), b"{not-json").unwrap();
    let (bad_code, _, _, bad_stderr) = cli_raw(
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
            "bad-contract.json",
        ],
    );
    assert_ne!(bad_code, 0, "坏配置必须阻止通过");
    assert_eq!(bad_code, 2);
    assert!(!bad_stderr.is_empty() || bad_code == 2);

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
    let report_dir = root.join("masked-report");
    cli(
        &root,
        &user,
        &[
            "report",
            "--project",
            "dual",
            "--run-id",
            &run_id,
            "--out-dir",
            report_dir.to_str().unwrap(),
        ],
        0,
    );
    publish_masked_report(&report_dir, &root, &artifacts);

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
    cli(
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

    let events = Command::new(env!("CARGO_BIN_EXE_datarepro"))
        .current_dir(&root)
        .env("LOCALAPPDATA", &user)
        .env("XDG_DATA_HOME", &user)
        .args([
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
        ])
        .output()
        .unwrap();
    restore_work_inputs(&dual, &root.join("s1.csv"));
    assert_eq!(events.status.code(), Some(4));
    let event_stdout = String::from_utf8(events.stdout).unwrap();
    let event_lines: Vec<&str> = event_stdout.lines().collect();
    assert!(event_stream_has_terminal(&event_lines));
    let truncated: Vec<&str> = event_lines[..event_lines.len() - 1].to_vec();
    assert!(
        !event_stream_has_terminal(&truncated),
        "丢失终态必须判定为不能通过"
    );

    let reduced = cli(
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
            "reduce-d5-07",
        ],
        0,
    );
    restore_work_inputs(&dual, &root.join("s1.csv"));
    let sample = PathBuf::from(reduced["data"]["sample_path"].as_str().unwrap());
    let mut origin = sample.as_os_str().to_os_string();
    origin.push(".origin-map.json");

    bind_user_dir(&user);
    let draft = extract_and_freeze_case_expectation(&ExtractCaseExpectationRequest {
        project_dir: dual.clone(),
        parent_run_id: run_id,
        sample_path: sample.clone(),
        independently_rechecked: true,
        stable: true,
        confirmation: BaselineConfirmation {
            confirmed: true,
            note: "S1 基准两条独立货号数量已确认".into(),
        },
        required_positives: s1_required_positives(),
        left_adapter: load_adapter_ref(&left).unwrap(),
        right_adapter: load_adapter_ref(&right).unwrap(),
        draft_path: root.join("formal.json"),
    })
    .unwrap();
    write_case_pack(&WriteCasePackRequest {
        pack_dir: root.join("pack"),
        origin_map_dir: root.join("local-origin"),
        origin_map_path: Some(PathBuf::from(origin)),
        case_id: "case-s1".into(),
        draft,
        sample_path: sample,
        contract_path: root.join("contract.json"),
        seed_path: root.join("seed.dat"),
        left_alias: "sample-a".into(),
        right_alias: "sample-b".into(),
    })
    .unwrap();
    cli(
        &root,
        &user,
        &[
            "case",
            "--project",
            "dual",
            "--pack",
            "pack",
            "--case-id",
            "case-s1",
            "--left-adapter",
            left.to_str().unwrap(),
            "--right-adapter",
            right.to_str().unwrap(),
            "--work-dir",
            "case-publish-work",
        ],
        0,
    );
    restore_work_inputs(&dual, &root.join("pack").join("sample.csv"));

    let pack = "dual/cases/case-s1";
    let (fault_code, fault_body, _, _) = cli_raw(
        &root,
        &user,
        &[
            "verify",
            "--project",
            "dual",
            "--pack",
            pack,
            "--scope",
            "full",
            "--baseline-adapter",
            left.to_str().unwrap(),
            "--candidate-adapter",
            right.to_str().unwrap(),
            "--original",
            "s1.csv",
        ],
    );
    restore_work_inputs(&dual, &root.join("s1.csv"));
    assert_ne!(fault_code, 0, "故障 B 必须阻止通过");
    assert_eq!(fault_code, 1);
    assert_eq!(fault_body["ok"], false);

    let verify_report = root.join("verify-success");
    let correct = cli(
        &root,
        &user,
        &[
            "verify",
            "--project",
            "dual",
            "--pack",
            pack,
            "--scope",
            "full",
            "--baseline-adapter",
            left.to_str().unwrap(),
            "--candidate-adapter",
            candidate.to_str().unwrap(),
            "--original",
            "s1.csv",
            "--report-dir",
            verify_report.to_str().unwrap(),
        ],
        0,
    );
    restore_work_inputs(&dual, &root.join("s1.csv"));
    assert_eq!(correct["ok"], true);
    assert_eq!(correct["data"]["conclusion"], "full_pass");
    assert!(verify_report.join("verify-report.json").is_file());
    publish_masked_report(&verify_report, &root, &artifacts);

    let summary = json!({
        "success_exit": 0,
        "fault_b_exit": fault_code,
        "bad_config_exit": bad_code,
        "lost_terminal_blocked": true,
        "correct_conclusion": correct["data"]["conclusion"],
        "artifacts": [
            "masked-report",
            "verify-success/verify-report.json"
        ]
    });
    fs::write(
        artifacts.join("ci-summary.json"),
        serde_json::to_vec_pretty(&summary).unwrap(),
    )
    .unwrap();
    println!(
        "d5-07 success=0 fault_b={fault_code} bad_config={bad_code} lost_terminal=blocked artifacts={}",
        artifacts.display()
    );

    let _ = fs::remove_dir_all(&root);
}
