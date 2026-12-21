use std::collections::BTreeMap;

use datarepro_core::canonical::{
    canonicalize_raw_cell, canonicalize_typed_value, CanonicalValue, CompositeKey,
};
use datarepro_core::contract::{FieldType, TypedValue};
use datarepro_core::rules::{DecimalSpec, FieldRuleSpec, RoundingMode, TextNormalization};
use datarepro_core::tabular::CellRawValue;
use rust_decimal::Decimal;
use std::str::FromStr;

fn text_spec(name: &str, norm: TextNormalization) -> FieldRuleSpec {
    FieldRuleSpec {
        canonical_name: name.into(),
        field_type: FieldType::Text,
        text_norm: norm,
        decimal: None,
        date_format: None,
        null_markers: vec![],
    }
}

#[test]
fn s2_leading_zero_and_unicode_nfc_and_four_empty_zero_semantics() {
    let sku_spec = text_spec("sku", TextNormalization::default());
    let v_00123 =
        canonicalize_typed_value(Some(&TypedValue::Text("00123".into())), &sku_spec).unwrap();
    let v_123 = canonicalize_typed_value(Some(&TypedValue::Text("123".into())), &sku_spec).unwrap();
    assert_ne!(v_00123, v_123, "默认原样比较时 00123 与 123 必须不同");

    // Unicode 规范化默认关闭，显式开启 NFC 后才将组合字符等价
    let nfd = "e\u{0301}"; // NFD: 'e' + combining acute
    let nfc = "\u{00e9}"; // NFC: 'é'
    let raw_spec = text_spec("name", TextNormalization::default());
    assert_ne!(
        canonicalize_typed_value(Some(&TypedValue::Text(nfd.into())), &raw_spec).unwrap(),
        canonicalize_typed_value(Some(&TypedValue::Text(nfc.into())), &raw_spec).unwrap()
    );
    let nfc_spec = text_spec(
        "name",
        TextNormalization {
            unicode_nfc: true,
            ..Default::default()
        },
    );
    assert_eq!(
        canonicalize_typed_value(Some(&TypedValue::Text(nfd.into())), &nfc_spec).unwrap(),
        canonicalize_typed_value(Some(&TypedValue::Text(nfc.into())), &nfc_spec).unwrap()
    );

    // 四类空/零语义严格区分：Missing、Null、空文本 ""、零 0
    let missing = canonicalize_raw_cell(None, &sku_spec).unwrap();
    let null = canonicalize_raw_cell(Some(&CellRawValue::Null), &sku_spec).unwrap();
    let empty_str = canonicalize_raw_cell(Some(&CellRawValue::text("")), &sku_spec).unwrap();
    let int_spec = FieldRuleSpec {
        canonical_name: "qty".into(),
        field_type: FieldType::Integer,
        text_norm: TextNormalization::default(),
        decimal: None,
        date_format: None,
        null_markers: vec![],
    };
    let zero = canonicalize_raw_cell(Some(&CellRawValue::text("0")), &int_spec).unwrap();

    assert_eq!(missing, CanonicalValue::Missing);
    assert_eq!(null, CanonicalValue::Null);
    assert_eq!(empty_str, CanonicalValue::Text(String::new()));
    assert_eq!(zero, CanonicalValue::Integer(0));
    assert_ne!(missing, null);
    assert_ne!(null, empty_str);
    assert_ne!(empty_str, zero);
}

#[test]
fn composite_key_prevents_delimiter_collision_and_rejects_empty_components() {
    let keys = vec!["k1".to_string(), "k2".to_string()];

    let mut row_a = BTreeMap::new();
    row_a.insert("k1".into(), CanonicalValue::Text("a;b".into()));
    row_a.insert("k2".into(), CanonicalValue::Text("c".into()));

    let mut row_b = BTreeMap::new();
    row_b.insert("k1".into(), CanonicalValue::Text("a".into()));
    row_b.insert("k2".into(), CanonicalValue::Text("b;c".into()));

    let ka = CompositeKey::build(&keys, &row_a).unwrap();
    let kb = CompositeKey::build(&keys, &row_b).unwrap();
    assert_ne!(ka, kb, "不同元组分隔方式绝不能碰撞");

    // 文本 "123" 与 "00123" 及整数 123 键均不同
    let mut r_t1 = BTreeMap::new();
    r_t1.insert("k1".into(), CanonicalValue::Text("00123".into()));
    let mut r_t2 = BTreeMap::new();
    r_t2.insert("k1".into(), CanonicalValue::Text("123".into()));
    let mut r_i = BTreeMap::new();
    r_i.insert("k1".into(), CanonicalValue::Integer(123));

    let k_single = vec!["k1".to_string()];
    let kt1 = CompositeKey::build(&k_single, &r_t1).unwrap();
    let kt2 = CompositeKey::build(&k_single, &r_t2).unwrap();
    let ki = CompositeKey::build(&k_single, &r_i).unwrap();
    assert_ne!(kt1, kt2);
    assert_ne!(kt2, ki);

    // 空串、Null、Missing 均归为无效键
    let mut r_empty = BTreeMap::new();
    r_empty.insert("k1".into(), CanonicalValue::Text(String::new()));
    assert!(CompositeKey::build(&k_single, &r_empty).is_err());
}

#[test]
fn decimal_rounding_overflow_and_invalid_date_preserve_raw_value_without_zero_fill() {
    let amount_spec = FieldRuleSpec {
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
    };

    // 精确十进制舍入（2.345 HalfUp -> 2.35）
    let rounded =
        canonicalize_typed_value(Some(&TypedValue::Decimal("2.345".into())), &amount_spec).unwrap();
    assert_eq!(
        rounded,
        CanonicalValue::Decimal(Decimal::from_str("2.35").unwrap())
    );

    // 非法金额与溢出保留原值并报错，绝不补零
    let bad_amt = canonicalize_typed_value(Some(&TypedValue::Text("12.3.4".into())), &amount_spec)
        .unwrap_err();
    assert_eq!(bad_amt.raw_value, "12.3.4");
    assert_eq!(bad_amt.code, "INVALID_DECIMAL");

    let huge = "9".repeat(40);
    let overflow =
        canonicalize_typed_value(Some(&TypedValue::Text(huge.clone())), &amount_spec).unwrap_err();
    assert_eq!(overflow.raw_value, huge);
    assert_eq!(overflow.code, "DECIMAL_OVERFLOW");

    // 日期严格按显式格式解析，非法日期保留原值
    let date_spec = FieldRuleSpec {
        canonical_name: "biz_date".into(),
        field_type: FieldType::Date,
        text_norm: TextNormalization::default(),
        decimal: None,
        date_format: Some("%m/%d/%Y".into()),
        null_markers: vec![],
    };
    let ok_date =
        canonicalize_typed_value(Some(&TypedValue::Text("03/04/2026".into())), &date_spec).unwrap();
    assert_eq!(ok_date, CanonicalValue::Date("2026-03-04".into()));

    let bad_date =
        canonicalize_typed_value(Some(&TypedValue::Text("2026-03-04".into())), &date_spec)
            .unwrap_err();
    assert_eq!(bad_date.raw_value, "2026-03-04");
    assert_eq!(bad_date.code, "INVALID_DATE");
}
