//! D7-04 CLI 端到端验证：列选择预览、保护拦截、复验导出、防覆盖、取消与扩展禁用退化 V1 摘要。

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
    let dir = std::env::temp_dir().join(format!("d7-04-cli-{}-{nonce}", std::process::id()));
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
    let contract = CompareContract {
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
            adapter_bin(exe).to_str().unwrap(),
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

fn sku_token(sku: &str) -> String {
    let mut fields = BTreeMap::new();
    fields.insert("sku".into(), CanonicalValue::Text(sku.into()));
    CompositeKey::build(&["sku".into()], &fields).unwrap().token
}

#[test]
fn d7_04_cli_sanitize_preview_export_no_leak_no_overwrite_cancel_and_v1_degrade() {
    let root = temp_root();
    let user = root.join("user");
    let proj = root.join("proj");
    let contract = root.join("contract.json");
    let sample = root.join("sample.csv");
    let seed = root.join("seed.dat");
    fs::create_dir_all(&user).unwrap();
    write_contract(&contract);
    fs::write(&seed, b"d7-04-cli-seed").unwrap();
    fs::write(
        &sample,
        concat!(
            "sku,product_name,qty,unit_price,amount,updated_at\n",
            "123,SYN_CLIENT_SECRET_A,10,10.00,100.00,2026-12-01T10:00:00Z\n",
            "00123,SYN_CLIENT_SECRET_A,25,10.00,250.00,2026-12-01T10:00:00Z\n"
        ),
    )
    .unwrap();

    cli(
        &root,
        &user,
        &[
            "project",
            "init",
            "--dir",
            proj.to_str().unwrap(),
            "--name",
            "d7-04",
            "--mode",
            "dual",
        ],
        0,
    );
    let left = register(
        &root,
        &user,
        "sample-a",
        "datarepro-sample-adapter-a",
        &format!("datarepro-sample-adapter-a@{}", env!("CARGO_PKG_VERSION")),
    );
    let right = register(
        &root,
        &user,
        "sample-b",
        "datarepro-sample-adapter-b",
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
            left.to_str().unwrap(),
            "--right-adapter",
            right.to_str().unwrap(),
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

    // 1. 预览受保护列被拒（退出码 2）
    let bad_prev = cli(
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
            "sku,amount",
        ],
        2,
    );
    assert_eq!(bad_prev["data"]["rejections"].as_array().unwrap().len(), 2);

    // 2. 预览合法列，含剩余敏感类别与禁止匿名声明
    let ok_prev = cli(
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
            "product_name,updated_at",
        ],
        0,
    );
    assert_eq!(ok_prev["data"]["network_transmission_enabled"], false);
    assert!(ok_prev["data"]["anonymization_disclaimer"]
        .as_str()
        .unwrap()
        .contains("不能证明副本已完全匿名"));

    // 3. 导出含两轮复验通过的脱敏副本到独立目录
    let out_dir = root.join("share_out");
    let exp = cli(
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
            left.to_str().unwrap(),
            "--right-adapter",
            right.to_str().unwrap(),
            "--columns",
            "product_name,updated_at",
            "--out-dir",
            out_dir.to_str().unwrap(),
            "--name",
            "s1_pack",
            "--include-sample",
        ],
        0,
    );
    assert_eq!(exp["data"]["reproducible_copy_ready"], true);
    assert_eq!(
        exp["data"]["attachment_scope"],
        "sanitized_copy_and_summary"
    );
    assert_eq!(exp["data"]["mapping_exported"], false);
    assert_eq!(exp["data"]["claims_full_anonymization"], false);
    assert_eq!(exp["data"]["network_transmission_enabled"], false);

    // 检查输出目录文件：无原文、无映射、无本机绝对路径
    let report_text = fs::read_to_string(out_dir.join("s1_pack_sanitize_report.json")).unwrap();
    let copy_text = fs::read_to_string(out_dir.join("s1_pack_sanitized.csv")).unwrap();
    assert!(!report_text.contains("SYN_CLIENT_SECRET_A"));
    assert!(!copy_text.contains("SYN_CLIENT_SECRET_A"));
    assert!(!report_text.contains(&root.to_string_lossy().to_string()));
    assert!(!report_text.contains("C:\\") && !report_text.contains("F:\\"));

    // 4. 目标已存在拒绝覆盖，且旧文件内容完好不变
    let before_report = report_text.clone();
    cli(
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
            left.to_str().unwrap(),
            "--right-adapter",
            right.to_str().unwrap(),
            "--columns",
            "product_name",
            "--out-dir",
            out_dir.to_str().unwrap(),
            "--name",
            "s1_pack",
            "--include-sample",
        ],
        2,
    );
    assert_eq!(
        fs::read_to_string(out_dir.join("s1_pack_sanitize_report.json")).unwrap(),
        before_report
    );

    // 5. 取消操作不写入也不覆盖
    let cancel_dir = root.join("cancel_out");
    cli(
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
            left.to_str().unwrap(),
            "--right-adapter",
            right.to_str().unwrap(),
            "--columns",
            "product_name",
            "--out-dir",
            cancel_dir.to_str().unwrap(),
            "--name",
            "cancelled_pack",
            "--include-sample",
            "--cancel",
        ],
        4,
    );
    assert!(!cancel_dir.exists());

    // 6. 禁用分享增强扩展：退化为普通 V1 默认脱敏摘要且不含样本文件、不含原值
    let v1_dir = root.join("v1_degraded");
    let v1_exp = cli(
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
            left.to_str().unwrap(),
            "--right-adapter",
            right.to_str().unwrap(),
            "--columns",
            "product_name",
            "--out-dir",
            v1_dir.to_str().unwrap(),
            "--name",
            "v1_only",
            "--include-sample",
            "--disable-share-extension",
        ],
        0,
    );
    assert_eq!(v1_exp["data"]["degraded_to_v1_summary"], true);
    assert_eq!(v1_exp["data"]["attachment_scope"], "v1_summary_only");
    assert!(!v1_dir.join("v1_only_sanitized.csv").exists());
    let v1_json = fs::read_to_string(v1_dir.join("v1_only.json")).unwrap();
    assert!(!v1_json.contains("SYN_CLIENT_SECRET_A"));
    assert!(!v1_json.contains("00123"));

    let _ = fs::remove_dir_all(&root);
}
