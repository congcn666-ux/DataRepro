//! D4-13 真实 CLI 端到端验证：默认未启用预筛、显式预筛命中加速、跨键累计触发回退全表（E07）。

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

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/synthetic/s1")
}

fn temp_root() -> PathBuf {
    let nonce = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("d4-13-cli-{}-{nonce}", std::process::id()));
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
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert_eq!(stdout.lines().count(), 1, "{stdout}");
    serde_json::from_str(stdout.trim()).unwrap()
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
    let path = root.join(format!("{alias}.json"));
    fs::write(
        &path,
        serde_json::to_vec_pretty(&body["data"]["reference"]).unwrap(),
    )
    .unwrap();
    path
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

fn key_token(sku: &str) -> String {
    let mut fields = BTreeMap::new();
    fields.insert("sku".into(), CanonicalValue::Text(sku.into()));
    CompositeKey::build(&["sku".into()], &fields).unwrap().token
}

#[test]
fn d4_13_cli_prescreen_accepted_and_cross_key_fallback_e07() {
    let root = temp_root();
    let user = root.join("user");
    let proj = root.join("proj");
    let contract = root.join("contract.json");
    let input = root.join("s1.csv");
    let seed = root.join("seed.dat");
    fs::create_dir(&user).unwrap();
    fs::copy(fixtures().join("s1_input.csv"), &input).unwrap();
    fs::write(&seed, "seed-d4-13").unwrap();
    write_s1_contract(&contract);

    cli(
        &root,
        &user,
        &[
            "project",
            "init",
            "--dir",
            proj.to_str().unwrap(),
            "--name",
            "d4-13",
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
            input.to_str().unwrap(),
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
        .find(|d| d.kind == DiffKind::Missing && d.key_token == key_token("00123"))
        .unwrap()
        .diff_id
        .clone();
    let amount_id = diffs
        .iter()
        .find(|d| {
            d.kind == DiffKind::Modified
                && d.key_token == key_token("123")
                && d.field.as_deref() == Some("amount")
        })
        .unwrap()
        .diff_id
        .clone();

    // 1) 默认策略 chunk：未启用预筛
    let chunk_res = cli(
        &root,
        &user,
        &[
            "reduce",
            "--project",
            proj.to_str().unwrap(),
            "--run-id",
            &run_id,
            "--diff-id",
            &missing_id,
            "--diff-id",
            &amount_id,
            "--input",
            input.to_str().unwrap(),
            "--seed",
            seed.to_str().unwrap(),
            "--left-adapter",
            left.to_str().unwrap(),
            "--right-adapter",
            right.to_str().unwrap(),
            "--strategy",
            "chunk",
            "--work-dir",
            "work-chunk",
        ],
        0,
    );
    assert_eq!(chunk_res["data"]["strategy"], "chunk");
    assert_eq!(chunk_res["data"]["prescreen"]["enabled"], false);
    assert_eq!(chunk_res["data"]["prescreen"]["outcome"], "not_enabled");
    assert_eq!(chunk_res["data"]["verification_status"], "verified");
    assert_eq!(
        chunk_res["data"]["origin_rows"],
        serde_json::json!([44, 799])
    );
    let chunk_judgments = chunk_res["data"]["search_judgments"].as_u64().unwrap();

    // 2) 显式启用 prescreen_chunk（双目标含 123 与 00123）：预筛直接命中 [44, 799] 并显著减少判定次数
    let pre_hit = cli(
        &root,
        &user,
        &[
            "reduce",
            "--project",
            proj.to_str().unwrap(),
            "--run-id",
            &run_id,
            "--diff-id",
            &missing_id,
            "--diff-id",
            &amount_id,
            "--input",
            input.to_str().unwrap(),
            "--seed",
            seed.to_str().unwrap(),
            "--left-adapter",
            left.to_str().unwrap(),
            "--right-adapter",
            right.to_str().unwrap(),
            "--strategy",
            "prescreen_chunk",
            "--work-dir",
            "work-prescreen-hit",
        ],
        0,
    );
    assert_eq!(pre_hit["data"]["strategy"], "prescreen_chunk");
    assert_eq!(pre_hit["data"]["prescreen"]["enabled"], true);
    assert_eq!(pre_hit["data"]["prescreen"]["outcome"], "accepted");
    assert_eq!(pre_hit["data"]["prescreen"]["fell_back_to_full"], false);
    assert_eq!(
        pre_hit["data"]["prescreen"]["prescreened_rows"],
        serde_json::json!([44, 799])
    );
    assert_eq!(pre_hit["data"]["verification_status"], "verified");
    assert_eq!(pre_hit["data"]["origin_rows"], serde_json::json!([44, 799]));
    let pre_hit_judgments = pre_hit["data"]["search_judgments"].as_u64().unwrap();
    assert!(
        pre_hit_judgments < chunk_judgments,
        "prescreen_hit={pre_hit_judgments} should be fewer than chunk={chunk_judgments}"
    );

    // 3) 真实跨键累计 E07：仅选中键 123 的 amount 修改；按键预筛仅留 [44] 遗漏累计行 [799]，
    // 完整判定为 Miss 后自动回退全表，最终精确保留 [44, 799] 并独立复验通过。
    let pre_fallback = cli(
        &root,
        &user,
        &[
            "reduce",
            "--project",
            proj.to_str().unwrap(),
            "--run-id",
            &run_id,
            "--diff-id",
            &amount_id,
            "--input",
            input.to_str().unwrap(),
            "--seed",
            seed.to_str().unwrap(),
            "--left-adapter",
            left.to_str().unwrap(),
            "--right-adapter",
            right.to_str().unwrap(),
            "--strategy",
            "prescreen_chunk",
            "--work-dir",
            "work-prescreen-fallback",
        ],
        0,
    );
    assert_eq!(pre_fallback["data"]["strategy"], "prescreen_chunk");
    assert_eq!(pre_fallback["data"]["prescreen"]["enabled"], true);
    assert_eq!(
        pre_fallback["data"]["prescreen"]["outcome"],
        "fallback_miss"
    );
    assert_eq!(pre_fallback["data"]["prescreen"]["verdict"], "miss");
    assert_eq!(pre_fallback["data"]["prescreen"]["fell_back_to_full"], true);
    assert_eq!(
        pre_fallback["data"]["prescreen"]["prescreened_rows"],
        serde_json::json!([44])
    );
    assert_eq!(
        pre_fallback["data"]["prescreen"]["starting_row_count"],
        1000
    );
    assert_eq!(pre_fallback["data"]["verification_status"], "verified");
    assert_eq!(
        pre_fallback["data"]["origin_rows"],
        serde_json::json!([44, 799])
    );

    restore_work_inputs(&proj, &input);
    let _ = fs::remove_dir_all(&root);
}
