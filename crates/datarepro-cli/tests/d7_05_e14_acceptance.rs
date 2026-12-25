//! D7-05 / E14：分享增强与退化行为综合端到端验收。
//!
//! 覆盖：
//! 1. E14 正样例：缺失依赖/未知列拦截 + 非关键列替换 + 两轮稳定复现有效副本 + 未处理敏感类别全部可见；
//! 2. E14 反样例 A：替换后目标不再复现（F12-T03）→ 不可用副本与可重放副本明确区分，不附带副本，原件不变；
//! 3. E14 反样例 B：替换后第二轮目标漂移 → 不可用副本明确区分，不附带副本，原件不变；
//! 4. 退化与 V1 回归：禁用扩展后退化为 V1 无样本摘要，且原生 `datarepro report` V1 普通摘要流程完全正常。

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;

use datarepro_core::canonical::{CanonicalValue, CompositeKey};
use datarepro_core::contract::FieldType;
use datarepro_core::diff::DiffKind;
use datarepro_core::rules::{
    CompareContract, DecimalSpec, FieldRuleSpec, IgnoredFieldRule, RoundingMode, TextNormalization,
};
use datarepro_infra::diff_store::DiffStore;
use datarepro_infra::hash::sha256_file_prefixed;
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

fn temp_root() -> PathBuf {
    let nonce = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("d7-05-e14-{}-{nonce}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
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

fn write_contract(path: &Path) {
    let mut input_map = BTreeMap::new();
    let mut out_map = BTreeMap::new();
    for col in [
        "sku",
        "product_name",
        "qty",
        "unit_price",
        "amount",
        "updated_at",
    ] {
        out_map.insert(col.to_string(), col.to_string());
        // 故意不在 input_mapping 中声明 updated_at，使其作为缺失依赖的未知列被 D7 策略拦截
        if col != "updated_at" {
            input_map.insert(col.to_string(), col.to_string());
        }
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
    let contract = CompareContract {
        protocol: 1,
        input_mapping: input_map,
        left_mapping: out_map.clone(),
        right_mapping: out_map,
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
    };
    fs::write(path, serde_json::to_vec_pretty(&contract).unwrap()).unwrap();
}

fn register_path(root: &Path, user: &Path, alias: &str, exe: &Path, build: &str) -> PathBuf {
    let body = cli(
        root,
        user,
        &[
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

fn sku_token(sku: &str) -> String {
    let mut fields = BTreeMap::new();
    fields.insert("sku".into(), CanonicalValue::Text(sku.into()));
    CompositeKey::build(&["sku".into()], &fields).unwrap().token
}

#[test]
fn e14_positive_negative_missing_dependency_drift_and_v1_degradation() {
    let root = temp_root();
    let user = root.join("user");
    let proj = root.join("proj");
    let contract = root.join("contract.json");
    let sample = root.join("sample.csv");
    let seed = root.join("seed.dat");
    fs::create_dir_all(&user).unwrap();
    write_contract(&contract);
    fs::write(&seed, b"e14-fixed-seed").unwrap();
    // 标准 6 列（其中 updated_at 在契约 input_mapping 中缺失，构成未知/缺失依赖列），含合成触发标记
    fs::write(
        &sample,
        concat!(
            "sku,product_name,qty,unit_price,amount,updated_at\n",
            "123,SYN_VIP_TRIGGER_E14,10,10.00,100.00,2026-12-01T10:00:00Z\n",
            "00123,SYN_VIP_TRIGGER_E14,25,10.00,250.00,2026-12-01T10:00:00Z\n"
        ),
    )
    .unwrap();
    let orig_digest = sha256_file_prefixed(&sample).unwrap();

    cli(
        &root,
        &user,
        &[
            "project",
            "init",
            "--dir",
            proj.to_str().unwrap(),
            "--name",
            "e14",
            "--mode",
            "dual",
        ],
        0,
    );
    let left_a = register_path(
        &root,
        &user,
        "sample-a",
        &adapter_bin("datarepro-sample-adapter-a"),
        &format!("datarepro-sample-adapter-a@{}", env!("CARGO_PKG_VERSION")),
    );
    let right_b = register_path(
        &root,
        &user,
        "sample-b",
        &adapter_bin("datarepro-sample-adapter-b"),
        &format!("datarepro-sample-adapter-b@{}", env!("CARGO_PKG_VERSION")),
    );

    let cmp = cli(
        &root,
        &user,
        &[
            "compare",
            "--project",
            proj.to_str().unwrap(),
            "--input",
            sample.to_str().unwrap(),
            "--seed",
            seed.to_str().unwrap(),
            "--left-adapter",
            left_a.to_str().unwrap(),
            "--right-adapter",
            right_b.to_str().unwrap(),
            "--contract",
            contract.to_str().unwrap(),
        ],
        1,
    );
    let run_id = cmp["data"]["manifest"]["run_id"]
        .as_str()
        .unwrap()
        .to_string();
    let store = DiffStore::open(proj.join("runs").join(&run_id).join("diffs.sqlite")).unwrap();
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
    cli(
        &root,
        &user,
        &[
            "target",
            "--project",
            proj.to_str().unwrap(),
            "--run-id",
            &run_id,
            "--diff-id",
            &missing_id,
            "--diff-id",
            &amount_id,
        ],
        0,
    );

    // 1. 复核缺失依赖（未映射未知列 updated_at）与业务键 sku 均被拦截
    let bad = cli(
        &root,
        &user,
        &[
            "sanitize",
            "preview",
            "--project",
            proj.to_str().unwrap(),
            "--run-id",
            &run_id,
            "--sample",
            sample.to_str().unwrap(),
            "--columns",
            "updated_at,sku",
        ],
        2,
    );
    let rej = bad["data"]["rejections"].as_array().unwrap();
    assert_eq!(rej.len(), 2);
    assert_eq!(rej[0]["classification"], "unknown");
    assert_eq!(rej[1]["classification"], "protected");

    // 2. E14 正样例：仅替换非关键列 product_name，两轮稳定复现 → 标为可重放有效副本，未处理敏感类别全部可见
    let ok_dir = root.join("e14_valid");
    let ok = cli(
        &root,
        &user,
        &[
            "sanitize",
            "export",
            "--project",
            proj.to_str().unwrap(),
            "--run-id",
            &run_id,
            "--sample",
            sample.to_str().unwrap(),
            "--seed",
            seed.to_str().unwrap(),
            "--left-adapter",
            left_a.to_str().unwrap(),
            "--right-adapter",
            right_b.to_str().unwrap(),
            "--columns",
            "product_name",
            "--out-dir",
            ok_dir.to_str().unwrap(),
            "--name",
            "e14_ok",
            "--include-sample",
        ],
        0,
    );
    assert_eq!(ok["data"]["reproducible_copy_ready"], true);
    assert_eq!(ok["data"]["verify_status"], "valid_reproducible_copy");
    assert!(ok["data"]["copy_usability_label"]
        .as_str()
        .unwrap()
        .contains("可重放有效副本"));
    assert!(ok_dir.join("e14_ok_sanitized.csv").is_file());
    let rem_cats = ok["data"]["remaining_sensitivity"]["remaining_categories"]
        .as_array()
        .unwrap();
    assert!(rem_cats.iter().any(|c| c == "business_identifier"));
    assert!(rem_cats.iter().any(|c| c == "target_value"));
    assert!(rem_cats.iter().any(|c| c == "unknown_unmapped_column"));
    assert!(rem_cats.iter().any(|c| c == "unselected_text_or_metadata"));

    // 3. E14 反样例 A：替换后不再复现（text_trigger）→ 明确标为不可用副本，绝不附带副本文件
    let trigger_exe = prepare_s3_copy(&root, "e14-text-trigger", "text_trigger");
    let right_trigger = register_path(
        &root,
        &user,
        "e14-text-trigger",
        &trigger_exe,
        "e14-text-trigger@0.1.0",
    );
    let miss_dir = root.join("e14_miss");
    let miss = cli(
        &root,
        &user,
        &[
            "sanitize",
            "export",
            "--project",
            proj.to_str().unwrap(),
            "--run-id",
            &run_id,
            "--sample",
            sample.to_str().unwrap(),
            "--seed",
            seed.to_str().unwrap(),
            "--left-adapter",
            left_a.to_str().unwrap(),
            "--right-adapter",
            right_trigger.to_str().unwrap(),
            "--columns",
            "product_name",
            "--out-dir",
            miss_dir.to_str().unwrap(),
            "--name",
            "e14_miss",
            "--include-sample",
        ],
        4,
    );
    assert_eq!(miss["data"]["reproducible_copy_ready"], false);
    assert_eq!(miss["data"]["verify_status"], "target_not_reproduced");
    assert!(miss["data"]["copy_usability_label"]
        .as_str()
        .unwrap()
        .contains("不可用副本"));
    assert_eq!(miss["data"]["attachment_scope"], "summary_only");
    assert!(!miss_dir.join("e14_miss_sanitized.csv").exists());

    // 4. E14 反样例 B：替换后第二轮漂移（drift）→ 明确标为不可用副本，绝不附带副本文件
    let drift_exe = prepare_s3_copy(&root, "e14-drift", "drift");
    let right_drift = register_path(&root, &user, "e14-drift", &drift_exe, "e14-drift@0.1.0");
    let drift_dir = root.join("e14_drift");
    let drift = cli(
        &root,
        &user,
        &[
            "sanitize",
            "export",
            "--project",
            proj.to_str().unwrap(),
            "--run-id",
            &run_id,
            "--sample",
            sample.to_str().unwrap(),
            "--seed",
            seed.to_str().unwrap(),
            "--left-adapter",
            left_a.to_str().unwrap(),
            "--right-adapter",
            right_drift.to_str().unwrap(),
            "--columns",
            "product_name",
            "--out-dir",
            drift_dir.to_str().unwrap(),
            "--name",
            "e14_drift",
            "--include-sample",
        ],
        4,
    );
    assert_eq!(drift["data"]["reproducible_copy_ready"], false);
    assert_eq!(drift["data"]["verify_status"], "drifted_across_rounds");
    assert!(drift["data"]["copy_usability_label"]
        .as_str()
        .unwrap()
        .contains("不可用副本"));
    assert!(!drift_dir.join("e14_drift_sanitized.csv").exists());

    // 5. 禁用分享增强扩展后退化回 V1 摘要，且不含样本与原值
    let deg_dir = root.join("e14_v1_degraded");
    let deg = cli(
        &root,
        &user,
        &[
            "sanitize",
            "export",
            "--project",
            proj.to_str().unwrap(),
            "--run-id",
            &run_id,
            "--sample",
            sample.to_str().unwrap(),
            "--seed",
            seed.to_str().unwrap(),
            "--left-adapter",
            left_a.to_str().unwrap(),
            "--right-adapter",
            right_b.to_str().unwrap(),
            "--columns",
            "product_name",
            "--out-dir",
            deg_dir.to_str().unwrap(),
            "--name",
            "v1_deg",
            "--include-sample",
            "--disable-share-extension",
        ],
        0,
    );
    assert_eq!(deg["data"]["degraded_to_v1_summary"], true);
    assert!(!deg_dir.join("v1_deg_sanitized.csv").exists());
    assert!(deg_dir.join("v1_deg.json").is_file());
    assert!(deg_dir.join("v1_deg.html").is_file());

    // 6. 回归原生 V1 普通摘要报告流程（`datarepro report`）：不含样本与原值
    let v1_dir = root.join("v1_native_report");
    let v1 = cli(
        &root,
        &user,
        &[
            "report",
            "--project",
            proj.to_str().unwrap(),
            "--run-id",
            &run_id,
            "--out-dir",
            v1_dir.to_str().unwrap(),
            "--name",
            "v1_native",
            "--format",
            "both",
        ],
        0,
    );
    assert_eq!(v1["data"]["masking_applied"], true);
    let v1_files: Vec<String> = fs::read_dir(&v1_dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(!v1_files.iter().any(|f| f.ends_with(".csv")));
    let v1_json = fs::read_to_string(v1_dir.join("v1_native.json")).unwrap();
    assert!(!v1_json.contains("SYN_VIP_TRIGGER_E14"));
    assert!(!v1_json.contains("00123"));

    // 全程原样本字节零变化
    assert_eq!(sha256_file_prefixed(&sample).unwrap(), orig_digest);

    let _ = fs::remove_dir_all(&root);
}
