use std::collections::BTreeMap;
use std::str::FromStr;

use datarepro_core::assertions::{
    compare_canonical_values, evaluate_side_assertions, CanonicalRecord, FieldComparisonOutcome,
};
use datarepro_core::canonical::CanonicalValue;
use datarepro_core::contract::FieldType;
use datarepro_core::rules::{
    compile_contract, AssertionSeverity, BusinessAssertionKind, BusinessAssertionSpec,
    CompareContract, DecimalSpec, FieldRuleSpec, IgnoredFieldRule, RoundingMode, TextNormalization,
};
use rust_decimal::Decimal;

fn sample_contract() -> CompareContract {
    let mut map = BTreeMap::new();
    for col in ["sku", "qty", "unit_price", "amount", "status"] {
        map.insert(col.to_string(), col.to_string());
    }

    CompareContract {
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
                    abs_tolerance: Some("0.01".into()),
                }),
                date_format: None,
                null_markers: vec![],
            },
            FieldRuleSpec {
                canonical_name: "status".into(),
                field_type: FieldType::Text,
                text_norm: TextNormalization::default(),
                decimal: None,
                date_format: None,
                null_markers: vec![],
            },
        ],
        business_keys: vec!["sku".into()],
        // 故意忽略 status 的跨版本差异，验证忽略字段不能抹掉独立断言失败！
        ignored_fields: vec![IgnoredFieldRule {
            field: "status".into(),
            reason: "测试忽略字段不影响独立断言".into(),
        }],
        allowed_changes: vec![],
        assertions: vec![
            BusinessAssertionSpec {
                rule_id: "qty-non-negative".into(),
                severity: AssertionSeverity::Blocking,
                check: BusinessAssertionKind::Range {
                    field: "qty".into(),
                    min: Some("0".into()),
                    max: None,
                },
            },
            BusinessAssertionSpec {
                rule_id: "amount-formula".into(),
                severity: AssertionSeverity::Blocking,
                check: BusinessAssertionKind::QtyTimesPriceEqualsAmount {
                    qty_field: "qty".into(),
                    unit_price_field: "unit_price".into(),
                    amount_field: "amount".into(),
                    tolerance: Some("0.01".into()),
                },
            },
            BusinessAssertionSpec {
                rule_id: "status-enum".into(),
                severity: AssertionSeverity::Blocking,
                check: BusinessAssertionKind::EnumValues {
                    field: "status".into(),
                    allowed: vec!["ACTIVE".into(), "INACTIVE".into()],
                },
            },
        ],
        protected_target_fields: vec![],
    }
}

/// 验收用例 F04-T01：两版数量均为负 → 虽跨版本比对相同，但两边各自报独立规则失败；
/// 且忽略字段（status）不能抹掉其上的独立枚举断言失败。
#[test]
fn f04_t01_both_sides_negative_qty_and_ignored_field_assertion_both_fail_independently() {
    let compiled = compile_contract(&sample_contract()).unwrap();

    let mut fields = BTreeMap::new();
    fields.insert("sku".into(), CanonicalValue::Text("00123".into()));
    fields.insert("qty".into(), CanonicalValue::Integer(-5));
    fields.insert(
        "unit_price".into(),
        CanonicalValue::Decimal(Decimal::from_str("10.00").unwrap()),
    );
    fields.insert(
        "amount".into(),
        CanonicalValue::Decimal(Decimal::from_str("-50.00").unwrap()),
    );
    fields.insert("status".into(), CanonicalValue::Text("UNKNOWN".into()));

    let recs = vec![CanonicalRecord { ordinal: 1, fields }];

    // A 和 B 拥有完全相同的记录，但两侧分别独立报 qty-non-negative 与 status-enum 失败
    let rep_a = evaluate_side_assertions("A", &recs, &compiled);
    let rep_b = evaluate_side_assertions("B", &recs, &compiled);

    assert_eq!(rep_a.blocking_failure_count(), 2);
    assert_eq!(rep_b.blocking_failure_count(), 2);
    assert!(rep_a
        .failures
        .iter()
        .any(|f| f.rule_id == "qty-non-negative" && f.observed_value == "-5"));
    assert!(rep_a
        .failures
        .iter()
        .any(|f| f.rule_id == "status-enum" && f.field == "status"));
    assert!(rep_b
        .failures
        .iter()
        .any(|f| f.rule_id == "qty-non-negative" && f.observed_value == "-5"));
}

/// 验收用例 F04-T02：金额偏差恰好等于容差 0.01 时通过且保留两侧原值；超出最小单位（0.0101）立即失败。
#[test]
fn f04_t02_decimal_tolerance_exact_boundary_passes_preserving_raw_and_exceeding_fails() {
    let compiled = compile_contract(&sample_contract()).unwrap();
    let amount_spec = compiled.field_index.get("amount").unwrap();

    let left = CanonicalValue::Decimal(Decimal::from_str("100.00").unwrap());
    let right_exact_tol = CanonicalValue::Decimal(Decimal::from_str("100.01").unwrap());
    let right_over_tol = CanonicalValue::Decimal(Decimal::from_str("100.0101").unwrap());

    let exact_res = compare_canonical_values(&left, &right_exact_tol, amount_spec);
    assert!(exact_res.is_equal_or_within_tolerance());
    assert_eq!(
        exact_res,
        FieldComparisonOutcome::WithinTolerance {
            left_value: "100.00".into(),
            right_value: "100.01".into(),
            abs_diff: "0.01".into(),
            tolerance: "0.01".into(),
        }
    );

    let over_res = compare_canonical_values(&left, &right_over_tol, amount_spec);
    assert!(!over_res.is_equal_or_within_tolerance());
    assert!(matches!(
        over_res,
        FieldComparisonOutcome::Different {
            abs_diff: Some(ref d),
            ..
        } if d == "0.0101"
    ));

    // 同时验证 QtyTimesPriceEqualsAmount 乘积校验的容差边界
    let mut ok_fields = BTreeMap::new();
    ok_fields.insert("sku".into(), CanonicalValue::Text("P1".into()));
    ok_fields.insert("qty".into(), CanonicalValue::Integer(3));
    ok_fields.insert(
        "unit_price".into(),
        CanonicalValue::Decimal(Decimal::from_str("10.00").unwrap()),
    );
    ok_fields.insert(
        "amount".into(),
        CanonicalValue::Decimal(Decimal::from_str("30.01").unwrap()),
    );
    ok_fields.insert("status".into(), CanonicalValue::Text("ACTIVE".into()));

    let ok_rep = evaluate_side_assertions(
        "A",
        &[CanonicalRecord {
            ordinal: 1,
            fields: ok_fields,
        }],
        &compiled,
    );
    assert_eq!(ok_rep.blocking_failure_count(), 0);

    let mut bad_fields = BTreeMap::new();
    bad_fields.insert("sku".into(), CanonicalValue::Text("P2".into()));
    bad_fields.insert("qty".into(), CanonicalValue::Integer(3));
    bad_fields.insert(
        "unit_price".into(),
        CanonicalValue::Decimal(Decimal::from_str("10.00").unwrap()),
    );
    bad_fields.insert(
        "amount".into(),
        CanonicalValue::Decimal(Decimal::from_str("30.02").unwrap()),
    );
    bad_fields.insert("status".into(), CanonicalValue::Text("ACTIVE".into()));

    let bad_rep = evaluate_side_assertions(
        "A",
        &[CanonicalRecord {
            ordinal: 1,
            fields: bad_fields,
        }],
        &compiled,
    );
    assert_eq!(bad_rep.blocking_failure_count(), 1);
    assert_eq!(bad_rep.failures[0].rule_id, "amount-formula");
}
