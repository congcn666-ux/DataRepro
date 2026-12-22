//! D5-06：独立进程运行 verify，核对退出码、缺原件诊断和离线报告。
use datarepro_core::canonical::{CanonicalValue, CompositeKey};
use datarepro_core::case_expect::{s1_required_positives, BaselineConfirmation};
use datarepro_core::contract::FieldType;
use datarepro_core::diff::DiffKind;
use datarepro_core::rules::{
    CompareContract, DecimalSpec, FieldRuleSpec, IgnoredFieldRule, RoundingMode, TextNormalization,
};
use datarepro_infra::case_expect::{
    extract_and_freeze_case_expectation, ExtractCaseExpectationRequest,
};
use datarepro_infra::case_pack::{write_case_pack, WriteCasePackRequest};
use datarepro_infra::diff_store::DiffStore;
use datarepro_infra::dual_compare::load_adapter_ref;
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
    let dir = std::env::temp_dir().join(format!("d5-06-{tag}-{}-{nonce}", std::process::id()));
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

fn assert_report_fields(data: &Value) {
    assert!(data["original_target"].is_string() || data["original_target"].is_object());
    assert!(data["positives_passed"].is_boolean());
    assert!(data["extra_change_count"].is_number());
    assert!(data["rule_failure_count"].is_number());
    assert_eq!(data["reduce_verification"], "case_pack_loaded");
    assert!(data.get("unexecuted_scope").is_some());
    assert!(data.get("original_status").is_some());
}

#[test]
fn verify_cli_exit_codes_and_offline_report_match_json() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let root = temp_root("cli");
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
    let candidate = register(
        &root,
        &user,
        "sample-c",
        adapter_bin("datarepro-sample-adapter-c").to_str().unwrap(),
        &format!("datarepro-sample-adapter-c@{}", env!("CARGO_PKG_VERSION")),
    );
    let new_error = register(
        &root,
        &user,
        "sample-new-error",
        adapter_bin("datarepro-sample-adapter-new-error")
            .to_str()
            .unwrap(),
        &format!(
            "datarepro-sample-adapter-new-error@{}",
            env!("CARGO_PKG_VERSION")
        ),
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
            "reduce-d5-06",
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
    let quick_report = root.join("verify-quick-report");
    let quick = cli(
        &root,
        &user,
        &[
            "verify",
            "--project",
            "dual",
            "--pack",
            pack,
            "--scope",
            "quick",
            "--baseline-adapter",
            left.to_str().unwrap(),
            "--candidate-adapter",
            candidate.to_str().unwrap(),
            "--report-dir",
            quick_report.to_str().unwrap(),
        ],
        0,
    );
    restore_work_inputs(&dual, &root.join(pack).join("sample.csv"));
    assert_eq!(quick["ok"], true);
    assert_eq!(quick["data"]["scope"], "quick");
    assert_eq!(quick["data"]["conclusion"], "quick_pass");
    assert_eq!(quick["data"]["full_pass"], false);
    assert_eq!(quick["data"]["unexecuted_scope"], "full");
    assert_eq!(quick["data"]["original_status"], "not_requested");
    assert_eq!(quick["data"]["positives_passed"], true);
    assert_report_fields(&quick["data"]);
    let quick_offline: Value =
        serde_json::from_slice(&fs::read(quick_report.join("verify-report.json")).unwrap())
            .unwrap();
    assert_eq!(quick_offline, quick["data"]);
    println!(
        "d5-06 quick exit=0 conclusion={} unexecuted={}",
        quick["data"]["conclusion"], quick["data"]["unexecuted_scope"]
    );

    let report_dir = root.join("verify-report");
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
            report_dir.to_str().unwrap(),
        ],
        0,
    );
    restore_work_inputs(&dual, &root.join("s1.csv"));
    assert_eq!(correct["ok"], true);
    assert_eq!(correct["data"]["conclusion"], "full_pass");
    assert_eq!(correct["data"]["full_pass"], true);
    assert_eq!(correct["data"]["positives_passed"], true);
    assert_eq!(correct["data"]["extra_change_count"], 0);
    assert!(correct["data"]["unexecuted_scope"].is_null());
    assert_report_fields(&correct["data"]);
    let offline: Value =
        serde_json::from_slice(&fs::read(report_dir.join("verify-report.json")).unwrap()).unwrap();
    assert_eq!(offline, correct["data"]);
    println!(
        "d5-06 full exit=0 conclusion={} report={}",
        correct["data"]["conclusion"], offline["conclusion"]
    );

    let missing = cli(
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
        ],
        4,
    );
    restore_work_inputs(&dual, &root.join(pack).join("sample.csv"));
    assert_eq!(missing["ok"], false);
    assert_eq!(missing["exit_code"], 4);
    assert!(missing["summary"].as_str().unwrap().contains("小表"));
    assert_eq!(missing["data"]["quick"]["conclusion"], "quick_pass");
    assert_eq!(missing["data"]["unexecuted_scope"], "full");
    assert_report_fields(&missing["data"]);
    println!(
        "d5-06 missing exit=4 summary={} quick={}",
        missing["summary"], missing["data"]["quick"]["conclusion"]
    );

    let failed = cli(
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
            new_error.to_str().unwrap(),
            "--original",
            "s1.csv",
        ],
        1,
    );
    restore_work_inputs(&dual, &root.join("s1.csv"));
    assert_eq!(failed["ok"], false);
    assert_eq!(failed["exit_code"], 1);
    assert_eq!(failed["data"]["conclusion"], "new_errors");
    assert_eq!(failed["data"]["full_pass"], false);
    assert_report_fields(&failed["data"]);
    println!(
        "d5-06 fail exit=1 conclusion={}",
        failed["data"]["conclusion"]
    );

    let _ = fs::remove_dir_all(&root);
}
