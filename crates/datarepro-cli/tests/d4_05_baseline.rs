//! D4-05：原件两轮、整表重建与仅表头基线，决定能否搜索。
use datarepro_core::baseline::BaselineDecisionKind;
use datarepro_core::canonical::{CanonicalValue, CompositeKey};
use datarepro_core::contract::FieldType;
use datarepro_core::diff::DiffKind;
use datarepro_core::rules::{
    CompareContract, DecimalSpec, FieldRuleSpec, IgnoredFieldRule, RoundingMode, TextNormalization,
};
use datarepro_core::tabular::CsvReadOptions;
use datarepro_infra::baseline_check::{
    run_baseline_check, BaselineCheckReport, BaselineCheckRequest,
};
use datarepro_infra::diff_store::DiffStore;
use datarepro_infra::dual_compare::load_adapter_ref;
use datarepro_infra::hash::sha256_file_prefixed;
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

fn temp_root() -> PathBuf {
    let nonce = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("d4-05-{}-{nonce}", std::process::id()));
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
fn s1_baseline_reuses_parent_run_and_allows_search() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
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
    let target = freeze_run_target(
        &dual,
        &run_id,
        &[missing.diff_id.clone(), amount.diff_id.clone()],
    )
    .unwrap();

    bind_user_dir(&user);
    let work = root.join("baseline");
    let report = run_baseline_check(&BaselineCheckRequest {
        project_dir: dual.clone(),
        original_path: root.join("s1.csv"),
        seed_path: root.join("seed.dat"),
        left_adapter: load_adapter_ref(&left).unwrap(),
        right_adapter: load_adapter_ref(&right).unwrap(),
        contract_path: None,
        profile_id: Some(
            baseline["data"]["manifest"]["profile_id"]
                .as_str()
                .unwrap()
                .into(),
        ),
        profile_revision: Some(
            baseline["data"]["manifest"]["profile_revision"]
                .as_u64()
                .unwrap() as u32,
        ),
        target,
        reuse_run_id: Some(run_id.clone()),
        work_dir: work,
        timeout_ms: 30_000,
        csv_options: CsvReadOptions::default(),
    })
    .unwrap();
    restore_work_inputs(&dual, &root.join("s1.csv"));

    assert_eq!(report.reused_run_id.as_deref(), Some(run_id.as_str()));
    assert_eq!(report.original_run_ids.len(), 2);
    assert_eq!(report.original_run_ids[0], run_id);
    assert_ne!(report.original_run_ids[1], run_id);
    assert!(report.original_fields_stable);
    assert_eq!(
        report.original_first.kind,
        datarepro_core::candidate_verdict::CandidateVerdictKind::Hit
    );
    assert_eq!(
        report.original_second.kind,
        datarepro_core::candidate_verdict::CandidateVerdictKind::Hit
    );
    assert_eq!(
        report.full_rebuild.as_ref().unwrap().kind,
        datarepro_core::candidate_verdict::CandidateVerdictKind::Hit
    );
    assert_eq!(
        report.header_only.as_ref().unwrap().kind,
        datarepro_core::candidate_verdict::CandidateVerdictKind::Miss
    );
    assert_eq!(report.decision.kind, BaselineDecisionKind::AllowSearch);
    assert!(report.decision.search_allowed);
    println!(
        "d4-05 reuse={} second={} full={} header={} decision={:?}",
        run_id,
        report.original_run_ids[1],
        report.full_rebuild_run_id.as_deref().unwrap(),
        report.header_only_run_id.as_deref().unwrap(),
        report.decision.kind
    );
    let _ = fs::remove_dir_all(&root);
}

fn write_probe_contract(path: &Path) {
    let mut map = BTreeMap::new();
    map.insert("sku".into(), "sku".into());
    map.insert("amount".into(), "amount".into());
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
                canonical_name: "amount".into(),
                field_type: FieldType::Decimal,
                text_norm: TextNormalization::default(),
                decimal: Some(DecimalSpec {
                    scale: 2,
                    rounding: RoundingMode::HalfUp,
                    abs_tolerance: None,
                }),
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
    fs::write(path, serde_json::to_vec_pretty(&contract).unwrap()).unwrap();
}

fn install_probe(root: &Path, name: &str, mode: &str, side: &str, digest: Option<&str>) -> PathBuf {
    let dir = root.join(name);
    fs::create_dir(&dir).unwrap();
    let exe = dir.join(if cfg!(windows) { "probe.exe" } else { "probe" });
    fs::copy(adapter_bin("datarepro-baseline-probe"), &exe).unwrap();
    fs::write(dir.join("probe.mode"), mode).unwrap();
    fs::write(dir.join("probe.side"), side).unwrap();
    if let Some(digest) = digest {
        fs::write(dir.join("probe.digest"), digest).unwrap();
    }
    exe
}

fn freeze_probe_target(dual: &Path, run_id: &str) -> datarepro_core::target::FrozenTarget {
    let diffs = DiffStore::open(dual.join("runs").join(run_id).join("diffs.sqlite"))
        .unwrap()
        .list_all_diff_items(run_id)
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
    freeze_run_target(
        dual,
        run_id,
        &[missing.diff_id.clone(), amount.diff_id.clone()],
    )
    .unwrap()
}

fn run_probe_baseline(mode: &str) -> (PathBuf, String, BaselineCheckReport) {
    let root = temp_root();
    let user = root.join("user");
    let dual = root.join("dual");
    fs::write(root.join("seed.dat"), b"fixed seed").unwrap();
    fs::write(
        root.join("input.csv"),
        "\"sku\",\"amount\"\n\"00123\",\"10.00\"\n\"123\",\"125.00\"\n",
    )
    .unwrap();
    write_probe_contract(&root.join("contract.json"));
    cli(
        &root,
        &user,
        &[
            "project", "init", "--dir", "dual", "--name", "dual", "--mode", "dual",
        ],
        0,
    );
    let digest = sha256_file_prefixed(&root.join("input.csv")).unwrap();
    let left_exe = install_probe(
        &root,
        "probe-a",
        mode,
        "a",
        if mode == "format" {
            Some(digest.as_str())
        } else {
            None
        },
    );
    let right_exe = install_probe(
        &root,
        "probe-b",
        mode,
        "b",
        if mode == "format" {
            Some(digest.as_str())
        } else {
            None
        },
    );
    let left = register(
        &root,
        &user,
        &format!("{mode}-a"),
        left_exe.to_str().unwrap(),
        "datarepro-baseline-probe-a@0.1.0",
    );
    let right = register(
        &root,
        &user,
        &format!("{mode}-b"),
        right_exe.to_str().unwrap(),
        "datarepro-baseline-probe-b@0.1.0",
    );
    let baseline = cli(
        &root,
        &user,
        &[
            "compare",
            "--project",
            "dual",
            "--input",
            "input.csv",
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
    restore_work_inputs(&dual, &root.join("input.csv"));
    let run_id = baseline["data"]["manifest"]["run_id"]
        .as_str()
        .unwrap()
        .to_string();
    let target = freeze_probe_target(&dual, &run_id);
    bind_user_dir(&user);
    let report = run_baseline_check(&BaselineCheckRequest {
        project_dir: dual.clone(),
        original_path: root.join("input.csv"),
        seed_path: root.join("seed.dat"),
        left_adapter: load_adapter_ref(&left).unwrap(),
        right_adapter: load_adapter_ref(&right).unwrap(),
        contract_path: None,
        profile_id: Some(
            baseline["data"]["manifest"]["profile_id"]
                .as_str()
                .unwrap()
                .into(),
        ),
        profile_revision: Some(
            baseline["data"]["manifest"]["profile_revision"]
                .as_u64()
                .unwrap() as u32,
        ),
        target,
        reuse_run_id: Some(run_id.clone()),
        work_dir: root.join("baseline"),
        timeout_ms: 30_000,
        csv_options: CsvReadOptions::default(),
    })
    .unwrap();
    restore_work_inputs(&dual, &root.join("input.csv"));
    (root, run_id, report)
}

#[test]
fn header_only_hit_returns_zero_rows() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (root, run_id, report) = run_probe_baseline("always");
    assert_eq!(report.reused_run_id.as_deref(), Some(run_id.as_str()));
    assert_eq!(
        report.header_only.as_ref().unwrap().kind,
        datarepro_core::candidate_verdict::CandidateVerdictKind::Hit
    );
    assert_eq!(
        report.decision.kind,
        BaselineDecisionKind::HeaderOnlyRecheck
    );
    assert_eq!(report.decision.remaining_data_rows, Some(0));
    assert!(report.decision.enter_recheck);
    assert!(!report.decision.search_allowed);
    assert!(report.decision.reason.contains("零数据行"));
    println!(
        "d4-05 F10-T04 reuse={} header={} rows=0",
        run_id,
        report.header_only_run_id.as_deref().unwrap()
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn full_rebuild_loss_stops_for_format_dependence() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (root, run_id, report) = run_probe_baseline("format");
    assert_eq!(report.reused_run_id.as_deref(), Some(run_id.as_str()));
    assert_eq!(
        report.full_rebuild.as_ref().unwrap().kind,
        datarepro_core::candidate_verdict::CandidateVerdictKind::Miss
    );
    assert!(report.header_only.is_none());
    assert_eq!(
        report.decision.kind,
        BaselineDecisionKind::StopFormatDependence
    );
    assert!(!report.decision.search_allowed);
    assert!(report.decision.reason.contains("格式"));
    println!(
        "d4-05 format reuse={} full={} stop",
        run_id,
        report.full_rebuild_run_id.as_deref().unwrap()
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn original_drift_does_not_start_search() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (root, run_id, report) = run_probe_baseline("drift");
    assert_eq!(report.reused_run_id.as_deref(), Some(run_id.as_str()));
    assert_eq!(
        report.original_first.kind,
        datarepro_core::candidate_verdict::CandidateVerdictKind::Hit
    );
    assert_ne!(
        report.original_second.kind,
        datarepro_core::candidate_verdict::CandidateVerdictKind::Hit
    );
    assert!(report.full_rebuild.is_none());
    assert_eq!(report.decision.kind, BaselineDecisionKind::StopDrift);
    assert!(!report.decision.search_allowed);
    println!(
        "d4-05 drift reuse={} second={} {:?}",
        run_id, report.original_run_ids[1], report.original_second.kind
    );
    let _ = fs::remove_dir_all(&root);
}
