//! D7-03：在脱敏副本上以两份全新工作区重放两轮并重新验证目标（F12-T03）。
//! 仅使用合成标记，不登记真实映射。

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;

use datarepro_core::candidate_verdict::CandidateVerdictKind;
use datarepro_core::canonical::{CanonicalValue, CompositeKey};
use datarepro_core::contract::FieldType;
use datarepro_core::diff::DiffKind;
use datarepro_core::project::{ProjectMode, RetentionPolicy};
use datarepro_core::rules::{
    CompareContract, DecimalSpec, FieldRuleSpec, IgnoredFieldRule, RoundingMode, TextNormalization,
};
use datarepro_core::tabular::CsvReadOptions;
use datarepro_core::target::FrozenTarget;
use datarepro_infra::adapter_registry::AdapterRef;
use datarepro_infra::diff_store::DiffStore;
use datarepro_infra::dual_compare::{
    load_adapter_ref, run_dual_import_compare, DualImportCompareRequest,
};
use datarepro_infra::hash::sha256_file_prefixed;
use datarepro_infra::project_store::ProjectStore;
use datarepro_infra::sanitize_verify::{
    reverify_original_sample, run_sanitized_copy_verify, SanitizeVerifyRequest,
    SanitizeVerifyStatus,
};
use datarepro_infra::target_store::freeze_run_target;
use serde_json::Value;

fn adapter_bin(name: &str) -> PathBuf {
    let mut path = PathBuf::from(env!("CARGO_BIN_EXE_datarepro"));
    path.set_file_name(if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    });
    path
}

fn temp_root(tag: &str) -> PathBuf {
    let nonce = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("d7-03-{tag}-{}-{nonce}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn register(root: &Path, user: &Path, alias: &str, exe: &Path, build: &str) -> AdapterRef {
    let out = Command::new(env!("CARGO_BIN_EXE_datarepro"))
        .current_dir(root)
        .env("LOCALAPPDATA", user)
        .env("XDG_DATA_HOME", user)
        .args([
            "adapter",
            "register",
            "--alias",
            alias,
            "--executable",
            exe.to_str().unwrap(),
            "--build-id",
            build,
            "--format",
            "csv",
            "--supports-reset",
            "--supports-trace",
            "--json",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let body: Value = serde_json::from_slice(&out.stdout).unwrap();
    let pin = root.join(format!("{alias}.json"));
    fs::write(
        &pin,
        serde_json::to_vec_pretty(&body["data"]["reference"]).unwrap(),
    )
    .unwrap();
    load_adapter_ref(&pin).unwrap()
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
    let dec = Some(DecimalSpec {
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
            field("unit_price", FieldType::Decimal, dec.clone()),
            field("amount", FieldType::Decimal, dec),
            field("updated_at", FieldType::Text, None),
        ],
        business_keys: vec!["sku".into()],
        ignored_fields: vec![IgnoredFieldRule {
            field: "updated_at".into(),
            reason: "时间戳可忽略".into(),
        }],
        allowed_changes: vec![],
        assertions: vec![],
        protected_target_fields: vec!["amount".into()],
    }
}

fn sku_token(sku: &str) -> String {
    let mut fields = BTreeMap::new();
    fields.insert("sku".into(), CanonicalValue::Text(sku.into()));
    CompositeKey::build(&["sku".into()], &fields).unwrap().token
}

fn freeze_s1_target_from_baseline(
    root: &Path,
    orig: &Path,
    seed: &Path,
    left: &AdapterRef,
    right: &AdapterRef,
    contract: &CompareContract,
) -> FrozenTarget {
    let base_proj = root.join("baseline-proj");
    ProjectStore::create(
        &base_proj,
        "d7-03-baseline",
        ProjectMode::DualImport,
        RetentionPolicy::WorkSession,
    )
    .unwrap();
    let contract_path = root.join("baseline-contract.json");
    fs::write(&contract_path, serde_json::to_vec_pretty(contract).unwrap()).unwrap();
    let cmp = run_dual_import_compare(&DualImportCompareRequest {
        project_dir: base_proj.clone(),
        input_path: orig.to_path_buf(),
        seed_path: seed.to_path_buf(),
        left_adapter: left.clone(),
        right_adapter: right.clone(),
        contract_path: Some(contract_path),
        profile_id: None,
        profile_revision: None,
        baseline_label: "baseline-A".into(),
        candidate_label: "candidate-B".into(),
        request_reduce: false,
        timeout_ms: 15_000,
    })
    .unwrap();
    let run_id = cmp.manifest.run_id;
    let store = DiffStore::open(base_proj.join("runs").join(&run_id).join("diffs.sqlite")).unwrap();
    let diffs = store.list_all_diff_items(&run_id).unwrap();
    let missing_id = diffs
        .iter()
        .find(|d| d.kind == DiffKind::Missing && d.key_token == sku_token("00123"))
        .unwrap()
        .diff_id
        .clone();
    let amount_id = diffs
        .iter()
        .find(|d| {
            d.kind == DiffKind::Modified
                && d.key_token == sku_token("123")
                && d.field.as_deref() == Some("amount")
        })
        .unwrap()
        .diff_id
        .clone();
    freeze_run_target(&base_proj, &run_id, &[missing_id, amount_id]).unwrap()
}

fn write_sample_csv(path: &Path) {
    fs::write(
        path,
        concat!(
            "sku,product_name,qty,unit_price,amount,updated_at\n",
            "123,SYN_VIP_TRIGGER_ALPHA,10,10.00,100.00,2026-12-01T10:00:00Z\n",
            "00123,SYN_VIP_TRIGGER_ALPHA,25,10.00,250.00,2026-12-01T10:00:00Z\n"
        ),
    )
    .unwrap();
}

fn prepare_s3_copy(root: &Path, name: &str, mode: &str) -> PathBuf {
    let dir = root.join(name);
    fs::create_dir_all(&dir).unwrap();
    let dst = dir.join(if cfg!(windows) {
        "s3-adapter.exe"
    } else {
        "s3-adapter"
    });
    fs::copy(adapter_bin("datarepro-s3-adapter"), &dst).unwrap();
    fs::write(dir.join("s3.mode"), mode).unwrap();
    fs::write(dir.join("s3.build"), format!("{name}@0.1.0")).unwrap();
    dst
}

#[test]
fn d7_03_valid_copy_and_f12_t03_miss_timeout_and_second_round_drift() {
    let root = temp_root("all");
    let user = root.join("user");
    fs::create_dir_all(&user).unwrap();
    // 绑定本进程的 LOCALAPPDATA / XDG_DATA_HOME，使进程内 register 与 run_dual_import_compare 读同一份登记库
    std::env::set_var("LOCALAPPDATA", &user);
    std::env::set_var("XDG_DATA_HOME", &user);

    let orig = root.join("sample.csv");
    let seed = root.join("seed.dat");
    write_sample_csv(&orig);
    fs::write(&seed, b"d7-03-fixed-seed").unwrap();
    let orig_digest = sha256_file_prefixed(&orig).unwrap();

    let contract = s1_contract();

    let left_a = register(
        &root,
        &user,
        "sample-a",
        &adapter_bin("datarepro-sample-adapter-a"),
        &format!("datarepro-sample-adapter-a@{}", env!("CARGO_PKG_VERSION")),
    );
    let right_b = register(
        &root,
        &user,
        "sample-b",
        &adapter_bin("datarepro-sample-adapter-b"),
        &format!("datarepro-sample-adapter-b@{}", env!("CARGO_PKG_VERSION")),
    );
    let target = freeze_s1_target_from_baseline(&root, &orig, &seed, &left_a, &right_b, &contract);

    // 1. 正向场景：替换 product_name 与 updated_at，在两份全新工作区重放两轮均命中且签名稳定
    let ok_req = SanitizeVerifyRequest {
        original_path: orig.clone(),
        sanitized_output_path: root.join("out-ok/sanitized.csv"),
        seed_path: seed.clone(),
        left_adapter: left_a.clone(),
        right_adapter: right_b,
        contract: contract.clone(),
        frozen_contract_json: None,
        target: target.clone(),
        template_deps: None,
        selected_columns: vec!["product_name".into(), "updated_at".into()],
        verify_work_root: root.join("verify-ok"),
        timeout_ms: 15_000,
        csv_options: CsvReadOptions::default(),
    };
    let ok_res = run_sanitized_copy_verify(&ok_req).unwrap();
    assert_eq!(
        ok_res.report.status,
        SanitizeVerifyStatus::ValidReproducibleCopy,
        "report={:#?}",
        ok_res.report
    );
    assert!(ok_res.report.registered_valid_copy);
    assert!(ok_res.report.fields_stable);
    assert!(ok_res.report.original_intact);
    assert_eq!(ok_res.report.rounds.len(), 2);
    assert_ne!(
        ok_res.report.rounds[0].workspace_project_dir,
        ok_res.report.rounds[1].workspace_project_dir
    );
    assert_eq!(ok_res.report.rounds[0].verdict, CandidateVerdictKind::Hit);
    assert_eq!(ok_res.report.rounds[1].verdict, CandidateVerdictKind::Hit);

    // 2. F12-T03：替换 product_name 后不再包含触发关键字 → 两轮均未命中，不得登记，原样本不变且原样本仍可复现
    let trigger_exe = prepare_s3_copy(&root, "s3-text-trigger", "text_trigger");
    let right_trigger = register(
        &root,
        &user,
        "s3-text-trigger",
        &trigger_exe,
        "s3-text-trigger@0.1.0",
    );
    let miss_req = SanitizeVerifyRequest {
        original_path: orig.clone(),
        sanitized_output_path: root.join("out-miss/sanitized.csv"),
        seed_path: seed.clone(),
        left_adapter: left_a.clone(),
        right_adapter: right_trigger,
        contract: contract.clone(),
        frozen_contract_json: None,
        target: target.clone(),
        template_deps: None,
        selected_columns: vec!["product_name".into()],
        verify_work_root: root.join("verify-miss"),
        timeout_ms: 15_000,
        csv_options: CsvReadOptions::default(),
    };
    let miss_res = run_sanitized_copy_verify(&miss_req).unwrap();
    assert_eq!(
        miss_res.report.status,
        SanitizeVerifyStatus::TargetNotReproduced
    );
    assert!(!miss_res.report.registered_valid_copy);
    assert!(miss_res.report.original_intact);
    assert_eq!(sha256_file_prefixed(&orig).unwrap(), orig_digest);
    // 原样本依然可以重新验证命中！
    let orig_recheck =
        reverify_original_sample(&miss_req, &root.join("reverify-orig-miss")).unwrap();
    assert_eq!(orig_recheck.verdict, CandidateVerdictKind::Hit);

    // 3. 超时/执行失败：两轮均 Unknown，不得登记，保留诊断与原件
    let timeout_exe = prepare_s3_copy(&root, "s3-timeout", "timeout");
    let right_timeout = register(&root, &user, "s3-timeout", &timeout_exe, "s3-timeout@0.1.0");
    let timeout_req = SanitizeVerifyRequest {
        original_path: orig.clone(),
        sanitized_output_path: root.join("out-timeout/sanitized.csv"),
        seed_path: seed.clone(),
        left_adapter: left_a.clone(),
        right_adapter: right_timeout,
        contract: contract.clone(),
        frozen_contract_json: None,
        target: target.clone(),
        template_deps: None,
        selected_columns: vec!["product_name".into()],
        verify_work_root: root.join("verify-timeout"),
        timeout_ms: 500,
        csv_options: CsvReadOptions::default(),
    };
    let timeout_res = run_sanitized_copy_verify(&timeout_req).unwrap();
    assert_eq!(
        timeout_res.report.status,
        SanitizeVerifyStatus::ExecutionOrTimeoutFailed
    );
    assert!(!timeout_res.report.registered_valid_copy);
    assert!(!timeout_res.report.diagnostics.is_empty());
    assert!(timeout_res.report.original_intact);

    // 4. 第二轮漂移：第一轮 Hit，第二轮漂移为 Miss → DriftedAcrossRounds，不得登记，原样本不变
    let drift_exe = prepare_s3_copy(&root, "s3-drift", "drift");
    let right_drift = register(&root, &user, "s3-drift", &drift_exe, "s3-drift@0.1.0");
    let drift_req = SanitizeVerifyRequest {
        original_path: orig.clone(),
        sanitized_output_path: root.join("out-drift/sanitized.csv"),
        seed_path: seed.clone(),
        left_adapter: left_a,
        right_adapter: right_drift,
        contract,
        frozen_contract_json: None,
        target,
        template_deps: None,
        selected_columns: vec!["product_name".into()],
        verify_work_root: root.join("verify-drift"),
        timeout_ms: 15_000,
        csv_options: CsvReadOptions::default(),
    };
    let drift_res = run_sanitized_copy_verify(&drift_req).unwrap();
    assert_eq!(
        drift_res.report.status,
        SanitizeVerifyStatus::DriftedAcrossRounds
    );
    assert!(!drift_res.report.registered_valid_copy);
    assert_eq!(
        drift_res.report.rounds[0].verdict,
        CandidateVerdictKind::Hit
    );
    assert_eq!(
        drift_res.report.rounds[1].verdict,
        CandidateVerdictKind::Miss
    );
    assert!(drift_res.report.original_intact);
    assert_eq!(sha256_file_prefixed(&orig).unwrap(), orig_digest);

    let _ = fs::remove_dir_all(&root);
}
