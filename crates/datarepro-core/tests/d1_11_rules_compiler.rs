use std::collections::BTreeMap;

use datarepro_core::contract::FieldType;
use datarepro_core::rules::{
    compile_contract, AllowedChangeRule, AssertionSeverity, BusinessAssertionKind,
    BusinessAssertionSpec, CompareContract, DecimalSpec, FieldRuleSpec, IgnoredFieldRule,
    RoundingMode, TextNormalization,
};

fn base_valid_contract() -> CompareContract {
    let mut left_mapping = BTreeMap::new();
    left_mapping.insert("sku".into(), "sku".into());
    left_mapping.insert("amount".into(), "amount".into());
    left_mapping.insert("order_date".into(), "order_date".into());
    left_mapping.insert("updated_at".into(), "updated_at".into());

    let mut right_mapping = BTreeMap::new();
    right_mapping.insert("item_code".into(), "sku".into());
    right_mapping.insert("total_amount".into(), "amount".into());
    right_mapping.insert("biz_date".into(), "order_date".into());
    right_mapping.insert("synced_at".into(), "updated_at".into());

    CompareContract {
        protocol: 1,
        input_mapping: left_mapping.clone(),
        left_mapping,
        right_mapping,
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
                    abs_tolerance: Some("0.01".into()),
                }),
                date_format: None,
                null_markers: vec![],
            },
            FieldRuleSpec {
                canonical_name: "order_date".into(),
                field_type: FieldType::Date,
                text_norm: TextNormalization::default(),
                decimal: None,
                date_format: Some("%Y-%m-%d".into()),
                null_markers: vec![],
            },
            FieldRuleSpec {
                canonical_name: "updated_at".into(),
                field_type: FieldType::DateTime,
                text_norm: TextNormalization::default(),
                decimal: None,
                date_format: Some("%Y-%m-%dT%H:%M:%SZ".into()),
                null_markers: vec![],
            },
        ],
        business_keys: vec!["sku".into()],
        ignored_fields: vec![IgnoredFieldRule {
            field: "updated_at".into(),
            reason: "同步时间戳每次导入不同".into(),
        }],
        allowed_changes: vec![AllowedChangeRule {
            rule_id: "allow-amount-rounding".into(),
            field: "amount".into(),
            reason: "版本B统一按两位舍入".into(),
            revision: 1,
            key_scope: None,
        }],
        assertions: vec![BusinessAssertionSpec {
            rule_id: "req-sku".into(),
            severity: AssertionSeverity::Blocking,
            check: BusinessAssertionKind::Required {
                field: "sku".into(),
            },
        }],
        protected_target_fields: vec![],
    }
}

#[test]
fn valid_contract_roundtrips_with_identical_canonical_json_regardless_of_field_order() {
    let c1 = base_valid_contract();
    let compiled1 = compile_contract(&c1).expect("valid contract compiles");

    // 往返序列化并颠倒 fields 顺序，规范化 JSON 必须完全一致
    let raw = serde_json::to_string(&c1).unwrap();
    let mut c2: CompareContract = serde_json::from_str(&raw).unwrap();
    c2.fields.reverse();
    let compiled2 = compile_contract(&c2).expect("reordered contract compiles");

    assert_eq!(compiled1.canonical_json, compiled2.canonical_json);
}

/// 验收用例 F04-T03：设置忽略业务键 → 阻止保存并精确定位冲突字段。
#[test]
fn f04_t03_ignoring_business_key_is_blocked_with_exact_field_path() {
    let mut c = base_valid_contract();
    c.ignored_fields.push(IgnoredFieldRule {
        field: "sku".into(),
        reason: "尝试忽略主键".into(),
    });

    let errs = compile_contract(&c).expect_err("ignoring business key must fail");
    assert!(
        errs.iter()
            .any(|v| v.field_path == "ignored_fields[1].field"
                && v.code == "IGNORE_BUSINESS_KEY_FORBIDDEN"),
        "unexpected violations: {errs:?}"
    );
}

#[test]
fn duplicate_mapping_and_missing_date_format_and_key_tolerance_are_rejected_with_paths() {
    // 1. 重复映射（两列映射到同一规范名 sku）
    let mut c_dup = base_valid_contract();
    c_dup.left_mapping.insert("sku_alt".into(), "sku".into());
    let errs_dup = compile_contract(&c_dup).expect_err("duplicate mapping must fail");
    assert!(
        errs_dup
            .iter()
            .any(|v| v.field_path.starts_with("left_mapping.")
                && v.code == "DUPLICATE_MAPPING_TARGET"),
        "unexpected violations: {errs_dup:?}"
    );

    // 2. 日期字段缺少显式 date_format
    let mut c_date = base_valid_contract();
    c_date.fields[2].date_format = None;
    let errs_date = compile_contract(&c_date).expect_err("missing date format must fail");
    assert!(
        errs_date
            .iter()
            .any(|v| v.field_path == "fields[2].date_format" && v.code == "MISSING_DATE_FORMAT"),
        "unexpected violations: {errs_date:?}"
    );

    // 3. 业务键禁止配置容差
    let mut c_tol = base_valid_contract();
    c_tol.fields[0].decimal = Some(DecimalSpec {
        scale: 0,
        rounding: RoundingMode::HalfUp,
        abs_tolerance: Some("0.01".into()),
    });
    let errs_tol = compile_contract(&c_tol).expect_err("key tolerance must fail");
    assert!(
        errs_tol
            .iter()
            .any(|v| v.field_path == "fields[0].decimal.abs_tolerance"
                && v.code == "BUSINESS_KEY_TOLERANCE_FORBIDDEN"),
        "unexpected violations: {errs_tol:?}"
    );
}
