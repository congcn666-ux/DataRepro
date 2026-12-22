//! D5-04：修复版精简样本快速验证。空导入目标消失但正向预期失败；正确 C 只显示快速通过。
use datarepro_core::candidate_verdict::CandidateVerdictKind;
use datarepro_core::canonical::{CanonicalValue, CompositeKey};
use datarepro_core::case_expect::{s1_required_positives, BaselineConfirmation};
use datarepro_core::case_verify::QuickVerifyConclusion;
use datarepro_core::contract::FieldType;
use datarepro_core::diff::DiffKind;
use datarepro_core::rules::{
    CompareContract, DecimalSpec, FieldRuleSpec, IgnoredFieldRule, RoundingMode, TextNormalization,
};
use datarepro_infra::case_expect::{
    extract_and_freeze_case_expectation, ExtractCaseExpectationRequest,
};
use datarepro_infra::case_pack::{write_case_pack, WriteCasePackRequest};
use datarepro_infra::case_verify::{run_quick_verify, QuickVerifyRequest};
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
    let dir = std::env::temp_dir().join(format!("d5-04-{tag}-{}-{nonce}", std::process::id()));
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

#[test]
fn empty_candidate_fails_positives_and_correct_c_is_quick_pass_only() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let root = temp_root("quick");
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
    let empty = register(
        &root,
        &user,
        "sample-empty",
        adapter_bin("datarepro-sample-adapter-empty")
            .to_str()
            .unwrap(),
        &format!(
            "datarepro-sample-adapter-empty@{}",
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
            "reduce-d5-04",
        ],
        0,
    );
    restore_work_inputs(&dual, &root.join("s1.csv"));
    let sample = PathBuf::from(reduced["data"]["sample_path"].as_str().unwrap());
    let mut origin = sample.as_os_str().to_os_string();
    origin.push(".origin-map.json");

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
    bind_user_dir(&user);

    let published = dual.join("cases").join("case-s1");
    let empty_report = run_quick_verify(&QuickVerifyRequest {
        project_dir: dual.clone(),
        pack_dir: published.clone(),
        baseline_adapter: load_adapter_ref(&left).unwrap(),
        candidate_adapter: load_adapter_ref(&empty).unwrap(),
        timeout_ms: 30_000,
    })
    .unwrap();
    restore_work_inputs(&dual, &published.join("sample.csv"));
    assert_eq!(
        empty_report.judgment.original_target,
        CandidateVerdictKind::Miss
    );
    assert!(!empty_report.judgment.positives_passed);
    assert_eq!(
        empty_report.judgment.conclusion,
        QuickVerifyConclusion::TargetGonePositivesFailed
    );
    assert!(!empty_report.judgment.full_scope_executed);
    assert!(!empty_report.judgment.full_pass);
    println!(
        "d5-04 empty target={:?} positives_passed={} extra={} conclusion={:?} full_pass={}",
        empty_report.judgment.original_target,
        empty_report.judgment.positives_passed,
        empty_report.judgment.extra_change_count,
        empty_report.judgment.conclusion,
        empty_report.judgment.full_pass
    );

    let correct = run_quick_verify(&QuickVerifyRequest {
        project_dir: dual.clone(),
        pack_dir: published.clone(),
        baseline_adapter: load_adapter_ref(&left).unwrap(),
        candidate_adapter: load_adapter_ref(&candidate).unwrap(),
        timeout_ms: 30_000,
    })
    .unwrap();
    restore_work_inputs(&dual, &published.join("sample.csv"));
    assert_eq!(correct.judgment.original_target, CandidateVerdictKind::Miss);
    assert!(correct.judgment.positives_passed);
    assert_eq!(correct.judgment.extra_change_count, 0);
    assert_eq!(correct.judgment.rule_failure_count, 0);
    assert_eq!(
        correct.judgment.conclusion,
        QuickVerifyConclusion::QuickPass
    );
    assert_eq!(correct.judgment.scope, "quick");
    assert!(!correct.judgment.full_scope_executed);
    assert!(!correct.judgment.full_pass);
    assert_eq!(correct.sample_digest, empty_report.sample_digest);
    assert_eq!(correct.seed_digest, empty_report.seed_digest);
    println!(
        "d5-04 correct target={:?} positives_passed={} extra={} rules={} conclusion={:?} scope={} full_executed={} full_pass={}",
        correct.judgment.original_target,
        correct.judgment.positives_passed,
        correct.judgment.extra_change_count,
        correct.judgment.rule_failure_count,
        correct.judgment.conclusion,
        correct.judgment.scope,
        correct.judgment.full_scope_executed,
        correct.judgment.full_pass
    );

    let _ = fs::remove_dir_all(&root);
}
