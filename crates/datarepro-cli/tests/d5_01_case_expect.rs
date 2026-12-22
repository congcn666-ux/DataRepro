//! D5-01：从真实 S1 约简样本提取两条独立货号，未复验或冲突基准只保留调查材料。
use datarepro_core::canonical::{CanonicalValue, CompositeKey};
use datarepro_core::case_expect::{
    s1_required_positives, BaselineConfirmation, CaseDraftKind, PositiveExpectation,
};
use datarepro_core::contract::FieldType;
use datarepro_core::diff::DiffKind;
use datarepro_core::rules::{
    AssertionSeverity, BusinessAssertionKind, BusinessAssertionSpec, CompareContract, DecimalSpec,
    FieldRuleSpec, IgnoredFieldRule, RoundingMode, TextNormalization,
};
use datarepro_infra::case_expect::{
    draft_is_formal, extract_and_freeze_case_expectation, ExtractCaseExpectationRequest,
};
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
    let dir = std::env::temp_dir().join(format!("d5-01-{tag}-{}-{nonce}", std::process::id()));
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

fn s1_contract(rule_breaking: bool) -> CompareContract {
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
    let assertions = if rule_breaking {
        vec![BusinessAssertionSpec {
            rule_id: "qty-min-100".into(),
            severity: AssertionSeverity::Blocking,
            check: BusinessAssertionKind::Range {
                field: "qty".into(),
                min: Some("100".into()),
                max: None,
            },
        }]
    } else {
        vec![]
    };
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
        assertions,
        protected_target_fields: vec![],
    }
}

fn write_s1_contract(path: &Path, rule_breaking: bool) {
    fs::write(
        path,
        serde_json::to_vec_pretty(&s1_contract(rule_breaking)).unwrap(),
    )
    .unwrap();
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

fn setup_s1(tag: &str, rule_breaking: bool) -> DualSetup {
    let root = temp_root(tag);
    let user = root.join("user");
    let dual = root.join("dual");
    fs::write(root.join("seed.dat"), b"fixed seed").unwrap();
    fs::copy(fixtures().join("s1_input.csv"), root.join("s1.csv")).unwrap();
    write_s1_contract(&root.join("contract.json"), rule_breaking);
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

fn reduce(setup: &DualSetup, work: &str) -> Value {
    let body = cli(
        &setup.root,
        &setup.user,
        &[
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
        ],
        0,
    );
    restore_work_inputs(&setup.dual, &setup.root.join("s1.csv"));
    body
}

fn extract(
    setup: &DualSetup,
    sample: &Path,
    independently_rechecked: bool,
    stable: bool,
    confirmed: bool,
    required: Vec<PositiveExpectation>,
    draft_name: &str,
) -> datarepro_core::case_expect::CaseExpectationDraft {
    extract_and_freeze_case_expectation(&ExtractCaseExpectationRequest {
        project_dir: setup.dual.clone(),
        parent_run_id: setup.run_id.clone(),
        sample_path: sample.to_path_buf(),
        independently_rechecked,
        stable,
        confirmation: BaselineConfirmation {
            confirmed,
            note: "S1 基准两条独立货号数量已确认".into(),
        },
        required_positives: required,
        left_adapter: load_adapter_ref(&setup.left).unwrap(),
        right_adapter: load_adapter_ref(&setup.right).unwrap(),
        draft_path: setup.root.join(draft_name),
    })
    .unwrap()
}

#[test]
fn s1_reduced_sample_freezes_two_independent_skus() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let setup = setup_s1("formal", false);
    freeze(&setup);
    let success = reduce(&setup, "reduce-d5-01");
    assert_eq!(success["data"]["verification_status"], "verified");
    assert_eq!(success["data"]["stability"], "stable");
    assert_eq!(success["data"]["origin_rows"], serde_json::json!([44, 799]));
    let sample = PathBuf::from(success["data"]["sample_path"].as_str().unwrap());
    assert!(sample.is_file());

    let formal = extract(
        &setup,
        &sample,
        true,
        true,
        true,
        s1_required_positives(),
        "formal.json",
    );
    assert_eq!(formal.kind, CaseDraftKind::Formal);
    assert!(draft_is_formal(&formal));
    assert_eq!(formal.positives, s1_required_positives());
    assert_eq!(formal.forbidden.conditions.len(), 2);
    assert!(!formal.binding.sample_digest.is_empty());
    assert!(!formal.binding.profile_digest.is_empty());
    assert!(!formal.binding.seed_digest.is_empty());
    assert!(!formal.binding.left_build.is_empty());
    assert!(!formal.binding.right_build.is_empty());
    let saved: Value =
        serde_json::from_slice(&fs::read(setup.root.join("formal.json")).unwrap()).unwrap();
    assert_eq!(saved["kind"], "formal");
    assert_eq!(saved["positives"][0]["sku"], "123");
    assert_eq!(saved["positives"][0]["qty"], 10);
    assert_eq!(saved["positives"][1]["sku"], "00123");
    assert_eq!(saved["positives"][1]["qty"], 25);

    let unverified = extract(
        &setup,
        &sample,
        false,
        true,
        true,
        s1_required_positives(),
        "unverified.json",
    );
    assert_eq!(unverified.kind, CaseDraftKind::Investigation);
    assert!(unverified.reason.contains("独立复验"));
    assert_eq!(unverified.positives, s1_required_positives());

    let conflict = extract(
        &setup,
        &sample,
        true,
        true,
        true,
        vec![
            PositiveExpectation {
                sku: "123".into(),
                qty: 99,
            },
            PositiveExpectation {
                sku: "00123".into(),
                qty: 25,
            },
        ],
        "conflict.json",
    );
    assert_eq!(conflict.kind, CaseDraftKind::Investigation);
    assert!(conflict.reason.contains("数量冲突"));

    let unconfirmed = extract(
        &setup,
        &sample,
        true,
        true,
        false,
        s1_required_positives(),
        "unconfirmed.json",
    );
    assert_eq!(unconfirmed.kind, CaseDraftKind::Investigation);
    assert!(unconfirmed.reason.contains("业务确认"));
}

#[test]
fn rule_breaking_baseline_stays_investigation() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let setup = setup_s1("rules", true);
    freeze(&setup);
    let draft = extract(
        &setup,
        &setup.root.join("s1.csv"),
        true,
        true,
        true,
        s1_required_positives(),
        "rule-break.json",
    );
    assert_eq!(draft.kind, CaseDraftKind::Investigation);
    assert!(draft.reason.contains("必需规则"));
    assert!(!draft.baseline_rule_failures.is_empty());
    assert_eq!(draft.positives, s1_required_positives());
}
