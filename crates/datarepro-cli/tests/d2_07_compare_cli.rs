//! D2-07 离线双快照 compare 与五类退出码子进程集成测试（覆盖 F16-T02）。

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use datarepro_core::contract::FieldType;
use datarepro_core::rules::{
    AssertionSeverity, BusinessAssertionKind, BusinessAssertionSpec, CompareContract, DecimalSpec,
    FieldRuleSpec, IgnoredFieldRule, RoundingMode, TextNormalization,
};
use std::sync::atomic::{AtomicU64, Ordering};

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_datarepro")
}

fn temp_dir(tag: &str) -> PathBuf {
    static SEQ: AtomicU64 = AtomicU64::new(1);
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "datarepro_d2_07_{tag}_{}_{}",
        std::process::id(),
        n
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn init_project(dir: &Path) {
    let out = Command::new(bin())
        .stdin(Stdio::null())
        .args([
            "project",
            "init",
            "--dir",
            dir.to_str().unwrap(),
            "--name",
            "D2-07 离线对照测试项目",
            "--mode",
            "snapshot",
            "--json",
        ])
        .output()
        .expect("run project init");
    assert_eq!(out.status.code(), Some(0), "init failed: {:?}", out);
}

fn write_s0_contract(path: &Path) {
    let mut left_map = BTreeMap::new();
    for col in [
        "sku",
        "product_name",
        "qty",
        "unit_price",
        "amount",
        "updated_at",
    ] {
        left_map.insert(col.to_string(), col.to_string());
    }
    let mut right_map = BTreeMap::new();
    right_map.insert("item_code".into(), "sku".into());
    right_map.insert("title".into(), "product_name".into());
    right_map.insert("quantity".into(), "qty".into());
    right_map.insert("price".into(), "unit_price".into());
    right_map.insert("total_amount".into(), "amount".into());
    right_map.insert("synced_at".into(), "updated_at".into());

    let contract = CompareContract {
        protocol: 1,
        input_mapping: left_map.clone(),
        left_mapping: left_map,
        right_mapping: right_map,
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
                canonical_name: "product_name".into(),
                field_type: FieldType::Text,
                text_norm: TextNormalization::default(),
                decimal: None,
                date_format: None,
                null_markers: vec![],
            },
            FieldRuleSpec {
                canonical_name: "qty".into(),
                field_type: FieldType::Integer,
                text_norm: TextNormalization::default(),
                decimal: None,
                date_format: None,
                null_markers: vec![],
            },
            FieldRuleSpec {
                canonical_name: "unit_price".into(),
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
            FieldRuleSpec {
                canonical_name: "updated_at".into(),
                field_type: FieldType::Text,
                text_norm: TextNormalization::default(),
                decimal: None,
                date_format: None,
                null_markers: vec![],
            },
        ],
        business_keys: vec!["sku".into()],
        ignored_fields: vec![IgnoredFieldRule {
            field: "updated_at".into(),
            reason: "S0 同步时间戳允许忽略".into(),
        }],
        allowed_changes: vec![],
        assertions: vec![],
        protected_target_fields: vec![],
    };
    fs::write(path, serde_json::to_vec_pretty(&contract).unwrap()).unwrap();
}

fn write_simple_contract(path: &Path, assertions: Vec<BusinessAssertionSpec>, ignore_key: bool) {
    let mut map = BTreeMap::new();
    for col in ["sku", "qty", "unit_price", "amount"] {
        map.insert(col.to_string(), col.to_string());
    }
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
                canonical_name: "qty".into(),
                field_type: FieldType::Integer,
                text_norm: TextNormalization::default(),
                decimal: None,
                date_format: None,
                null_markers: vec![],
            },
            FieldRuleSpec {
                canonical_name: "unit_price".into(),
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
        ignored_fields: if ignore_key {
            vec![IgnoredFieldRule {
                field: "sku".into(),
                reason: "非法忽略主键用于测试参数冲突".into(),
            }]
        } else {
            vec![]
        },
        allowed_changes: vec![],
        assertions,
        protected_target_fields: vec![],
    };
    fs::write(path, serde_json::to_vec_pretty(&contract).unwrap()).unwrap();
}

/// F16-T02：从独立子进程完整验证五类退出码（0 / 1 / 2 / 3 / 4）、双侧同错、禁用约简与失败侧零假缺失。
#[test]
fn f16_t02_compare_cli_exit_codes_0_1_2_3_4_and_no_false_missing_on_failed_side() {
    let dir = temp_dir("exit_codes");
    let proj_dir = dir.join("project");
    init_project(&proj_dir);

    let workspace_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    let s0_left = workspace_root.join("tests/fixtures/synthetic/s0/s0_left.csv");
    let s0_right = workspace_root.join("tests/fixtures/synthetic/s0/s0_right_reordered.csv");
    let s0_contract = dir.join("s0_contract.json");
    write_s0_contract(&s0_contract);

    // === 退出码 0：S0 等价对照，且确认离线模式 reduction_allowed = false ===
    let out0 = Command::new(bin())
        .stdin(Stdio::null())
        .args([
            "compare",
            "--project",
            proj_dir.to_str().unwrap(),
            "--left",
            s0_left.to_str().unwrap(),
            "--right",
            s0_right.to_str().unwrap(),
            "--contract",
            s0_contract.to_str().unwrap(),
            "--json",
        ])
        .output()
        .expect("run compare S0");
    assert_eq!(out0.status.code(), Some(0));
    assert!(out0.stderr.is_empty());
    let j0: serde_json::Value = serde_json::from_slice(&out0.stdout).unwrap();
    assert_eq!(j0["ok"], true);
    assert_eq!(j0["exit_code"], 0);
    assert_eq!(j0["data"]["manifest"]["status"], "completed");
    assert_eq!(j0["data"]["manifest"]["outcome"], "identical");
    assert_eq!(j0["data"]["manifest"]["reduction_allowed"], false);
    assert_eq!(j0["data"]["manifest"]["summary"]["identical_keys"], 10);

    // === 退出码 2（禁用快照约简）：传入 --reduce 必须直接拒绝 ===
    let out2_reduce = Command::new(bin())
        .stdin(Stdio::null())
        .args([
            "compare",
            "--project",
            proj_dir.to_str().unwrap(),
            "--left",
            s0_left.to_str().unwrap(),
            "--right",
            s0_right.to_str().unwrap(),
            "--contract",
            s0_contract.to_str().unwrap(),
            "--reduce",
            "--json",
        ])
        .output()
        .expect("run compare with --reduce");
    assert_eq!(out2_reduce.status.code(), Some(2));
    let j2_reduce: serde_json::Value = serde_json::from_slice(&out2_reduce.stdout).unwrap();
    assert_eq!(j2_reduce["exit_code"], 2);
    assert!(!out2_reduce.stderr.is_empty());

    // === 退出码 2（契约规则冲突：忽略业务键）===
    let bad_contract = dir.join("conflict_contract.json");
    write_simple_contract(&bad_contract, vec![], true);
    let simple_a = dir.join("a.csv");
    let simple_b = dir.join("b.csv");
    fs::write(&simple_a, "sku,qty,unit_price,amount\nS1,10,5.00,50.00\n").unwrap();
    fs::write(&simple_b, "sku,qty,unit_price,amount\nS1,10,5.00,55.00\n").unwrap();

    let out2_conflict = Command::new(bin())
        .stdin(Stdio::null())
        .args([
            "compare",
            "--project",
            proj_dir.to_str().unwrap(),
            "--left",
            simple_a.to_str().unwrap(),
            "--right",
            simple_b.to_str().unwrap(),
            "--contract",
            bad_contract.to_str().unwrap(),
            "--json",
        ])
        .output()
        .expect("run compare with rule conflict");
    assert_eq!(out2_conflict.status.code(), Some(2));

    // === 退出码 1（未批准字段差异）===
    let simple_contract = dir.join("simple_contract.json");
    write_simple_contract(&simple_contract, vec![], false);
    let out1_diff = Command::new(bin())
        .stdin(Stdio::null())
        .args([
            "compare",
            "--project",
            proj_dir.to_str().unwrap(),
            "--left",
            simple_a.to_str().unwrap(),
            "--right",
            simple_b.to_str().unwrap(),
            "--contract",
            simple_contract.to_str().unwrap(),
            "--json",
        ])
        .output()
        .expect("run compare with unapproved diff");
    assert_eq!(out1_diff.status.code(), Some(1));
    let j1_diff: serde_json::Value = serde_json::from_slice(&out1_diff.stdout).unwrap();
    assert_eq!(j1_diff["data"]["manifest"]["status"], "completed");
    assert_eq!(
        j1_diff["data"]["manifest"]["outcome"],
        "unapproved_differences"
    );
    assert_eq!(j1_diff["data"]["manifest"]["summary"]["modified_keys"], 1);

    // === 退出码 1（双侧同错触发阻塞性独立业务断言）===
    let assert_contract = dir.join("assert_contract.json");
    write_simple_contract(
        &assert_contract,
        vec![BusinessAssertionSpec {
            rule_id: "amt_eq".into(),
            severity: AssertionSeverity::Blocking,
            check: BusinessAssertionKind::QtyTimesPriceEqualsAmount {
                qty_field: "qty".into(),
                unit_price_field: "unit_price".into(),
                amount_field: "amount".into(),
                tolerance: Some("0.01".into()),
            },
        }],
        false,
    );
    let same_wrong = dir.join("same_wrong.csv");
    fs::write(
        &same_wrong,
        "sku,qty,unit_price,amount\nS1,10,5.00,999.00\n",
    )
    .unwrap();
    let out1_same_wrong = Command::new(bin())
        .stdin(Stdio::null())
        .args([
            "compare",
            "--project",
            proj_dir.to_str().unwrap(),
            "--left",
            same_wrong.to_str().unwrap(),
            "--right",
            same_wrong.to_str().unwrap(),
            "--contract",
            assert_contract.to_str().unwrap(),
            "--json",
        ])
        .output()
        .expect("run compare both-side wrong assertion");
    assert_eq!(out1_same_wrong.status.code(), Some(1));
    let j1_sw: serde_json::Value = serde_json::from_slice(&out1_same_wrong.stdout).unwrap();
    assert_eq!(
        j1_sw["data"]["manifest"]["summary"]["left_blocking_assertion_failures"],
        1
    );
    assert_eq!(
        j1_sw["data"]["manifest"]["summary"]["right_blocking_assertion_failures"],
        1
    );
    assert_eq!(
        j1_sw["data"]["manifest"]["outcome"],
        "unapproved_differences"
    );

    // === 退出码 3（右侧执行失败：0 字节空文件 -> 绝不进入归并，绝无假缺失！）===
    let broken_right = dir.join("empty_0byte.csv");
    fs::write(&broken_right, "").unwrap();
    let out3 = Command::new(bin())
        .stdin(Stdio::null())
        .args([
            "compare",
            "--project",
            proj_dir.to_str().unwrap(),
            "--left",
            simple_a.to_str().unwrap(),
            "--right",
            broken_right.to_str().unwrap(),
            "--contract",
            simple_contract.to_str().unwrap(),
            "--json",
        ])
        .output()
        .expect("run compare with broken right snapshot");
    assert_eq!(out3.status.code(), Some(3));
    let j3: serde_json::Value = serde_json::from_slice(&out3.stdout).unwrap();
    assert_eq!(j3["exit_code"], 3);
    assert_eq!(j3["data"]["manifest"]["status"], "failed");
    assert_eq!(j3["data"]["manifest"]["outcome"], "error");
    assert!(
        j3["data"]["manifest"]["summary"].is_null(),
        "单侧失败不得进入差异归并产生假缺失: {j3}"
    );
    assert_eq!(j3["data"]["manifest"]["diagnostics"][0]["side"], "right");

    // === 退出码 4（重复键歧义导致无法判定）===
    let dup_left = dir.join("dup_left.csv");
    fs::write(
        &dup_left,
        "sku,qty,unit_price,amount\nS1,10,5.00,50.00\nS1,12,5.00,60.00\n",
    )
    .unwrap();
    let out4 = Command::new(bin())
        .stdin(Stdio::null())
        .args([
            "compare",
            "--project",
            proj_dir.to_str().unwrap(),
            "--left",
            dup_left.to_str().unwrap(),
            "--right",
            simple_a.to_str().unwrap(),
            "--contract",
            simple_contract.to_str().unwrap(),
            "--json",
        ])
        .output()
        .expect("run compare with duplicate ambiguity");
    assert_eq!(out4.status.code(), Some(4));
    let j4: serde_json::Value = serde_json::from_slice(&out4.stdout).unwrap();
    assert_eq!(j4["exit_code"], 4);
    assert_eq!(j4["data"]["manifest"]["status"], "completed");
    assert_eq!(j4["data"]["manifest"]["outcome"], "inconclusive");
    assert_eq!(j4["data"]["manifest"]["summary"]["ambiguous_groups"], 1);
    assert_eq!(j4["data"]["manifest"]["summary"]["missing_keys"], 0);
    assert_eq!(j4["data"]["manifest"]["summary"]["added_keys"], 0);

    let _ = fs::remove_dir_all(&dir);
}
