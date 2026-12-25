//! D7-01：确定可替换字段与依赖保护（F12-T02）。
//! 仅使用合成字段标记，不登记任何真实业务映射。

use std::collections::BTreeMap;

use datarepro_core::contract::FieldType;
use datarepro_core::diff::DiffKind;
use datarepro_core::rules::{
    AllowedChangeRule, AssertionSeverity, BusinessAssertionKind, BusinessAssertionSpec,
    CompareContract, DecimalSpec, FieldRuleSpec, IgnoredFieldRule, RoundingMode, TextNormalization,
};
use datarepro_core::sanitize_policy::{
    analyze_replace_policy, validate_replace_selection, ColumnProtectionClass, DependencyKind,
    SensitiveCategory, TemplateDependencySpec,
};
use datarepro_core::target::{FrozenTarget, TargetBinding, TargetCondition};

fn sample_contract() -> CompareContract {
    let mut map = BTreeMap::new();
    for col in [
        "sku",
        "customer_name",
        "address_note",
        "qty",
        "unit_price",
        "amount",
        "region_code",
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
            field("customer_name", FieldType::Text, None),
            field("address_note", FieldType::Text, None),
            field("qty", FieldType::Integer, None),
            field("unit_price", FieldType::Decimal, dec.clone()),
            field("amount", FieldType::Decimal, dec),
            field("region_code", FieldType::Text, None),
            field("updated_at", FieldType::Text, None),
        ],
        business_keys: vec!["sku".into()],
        ignored_fields: vec![IgnoredFieldRule {
            field: "updated_at".into(),
            reason: "同步时间可忽略".into(),
        }],
        allowed_changes: vec![AllowedChangeRule {
            rule_id: "allow-region".into(),
            field: "region_code".into(),
            reason: "区域编码迁移".into(),
            revision: 1,
            key_scope: None,
        }],
        assertions: vec![BusinessAssertionSpec {
            rule_id: "qty-price-eq-amount".into(),
            severity: AssertionSeverity::Blocking,
            check: BusinessAssertionKind::QtyTimesPriceEqualsAmount {
                qty_field: "qty".into(),
                unit_price_field: "unit_price".into(),
                amount_field: "amount".into(),
                tolerance: Some("0.01".into()),
            },
        }],
        protected_target_fields: vec!["amount".into()],
    }
}

fn sample_target() -> FrozenTarget {
    FrozenTarget {
        binding: TargetBinding {
            profile_digest: "sha256:profile-syn".into(),
            seed_digest: "sha256:seed-syn".into(),
        },
        conditions: vec![
            TargetCondition {
                kind: DiffKind::Missing,
                key_token: "1;T:5:00123".into(),
                field: None,
                left_canonical_value: None,
                right_canonical_value: None,
            },
            TargetCondition {
                kind: DiffKind::Modified,
                key_token: "1;T:3:123".into(),
                field: Some("amount".into()),
                left_canonical_value: Some("D:100.00".into()),
                right_canonical_value: Some("D:350.00".into()),
            },
        ],
    }
}

#[test]
fn f12_t02_rejects_business_key_target_indirect_rule_template_and_unknown_columns() {
    let headers: Vec<String> = vec![
        "sku",
        "customer_name",
        "address_note",
        "qty",
        "unit_price",
        "amount",
        "region_code",
        "updated_at",
        "mystery_ext_col",
        "tpl_required_col",
    ]
    .into_iter()
    .map(String::from)
    .collect();

    let template = TemplateDependencySpec {
        template_name: "s1-case-template".into(),
        required_canonical_fields: vec!["qty".into()],
        required_input_columns: vec!["tpl_required_col".into()],
    };

    let plan = analyze_replace_policy(
        &headers,
        &sample_contract(),
        &sample_target(),
        Some(&template),
    );

    // 可替换列仅包含非键、非目标、非规则/模板依赖列
    assert_eq!(
        plan.replaceable_columns,
        vec!["customer_name", "address_note", "updated_at"]
    );
    assert_eq!(plan.unknown_columns, vec!["mystery_ext_col"]);
    assert!(plan.protected_columns.contains(&"sku".to_string()));
    assert!(plan.protected_columns.contains(&"amount".to_string()));
    assert!(plan.protected_columns.contains(&"qty".to_string()));
    assert!(plan.protected_columns.contains(&"unit_price".to_string()));
    assert!(plan.protected_columns.contains(&"region_code".to_string()));
    assert!(plan
        .protected_columns
        .contains(&"tpl_required_col".to_string()));

    // 验证 unit_price 是因 QtyTimesPriceEqualsAmount 间接依赖受保护
    let unit_price = plan
        .columns
        .iter()
        .find(|c| c.input_column == "unit_price")
        .unwrap();
    assert_eq!(unit_price.classification, ColumnProtectionClass::Protected);
    assert!(unit_price
        .dependencies
        .iter()
        .any(|d| d.kind == DependencyKind::AssertionDependency));

    // F12-T02：申请替换目标键、目标字段、规则间接依赖、允许变化、模板列、未知列均被拒绝并解释影响
    let rejected = validate_replace_selection(
        &plan,
        &[
            "sku".into(),
            "amount".into(),
            "unit_price".into(),
            "region_code".into(),
            "tpl_required_col".into(),
            "mystery_ext_col".into(),
        ],
    )
    .unwrap_err();
    assert_eq!(rejected.len(), 6);
    assert!(rejected[0].column == "sku" && rejected[0].reason.contains("业务键"));
    assert!(rejected[1].column == "amount" && rejected[1].reason.contains("目标"));
    assert!(rejected[2].column == "unit_price" && rejected[2].reason.contains("断言"));
    assert!(rejected[3].column == "region_code" && rejected[3].reason.contains("允许变化"));
    assert!(rejected[4].column == "tpl_required_col" && rejected[4].reason.contains("模板"));
    assert!(rejected[5].column == "mystery_ext_col" && rejected[5].classification == "unknown");
    for item in &rejected {
        assert!(!item.impact.is_empty());
    }
}

#[test]
fn non_critical_column_can_be_selected_individually_and_previews_remaining_sensitivity() {
    let headers: Vec<String> = vec![
        "sku",
        "customer_name",
        "address_note",
        "qty",
        "unit_price",
        "amount",
        "region_code",
        "updated_at",
        "mystery_ext_col",
    ]
    .into_iter()
    .map(String::from)
    .collect();

    let plan = analyze_replace_policy(&headers, &sample_contract(), &sample_target(), None);

    // 单独选择非关键列 customer_name
    let preview = validate_replace_selection(&plan, &["customer_name".into()]).unwrap();
    assert_eq!(preview.selected_columns, vec!["customer_name"]);
    // 剩余列包含所有未选中列（含另一个可替换列 address_note、业务键 sku、目标 amount、未知列 mystery_ext_col）
    assert!(preview
        .remaining_columns
        .iter()
        .any(|c| c.input_column == "address_note"
            && c.category == SensitiveCategory::UnselectedTextOrMetadata));
    assert!(preview
        .remaining_columns
        .iter()
        .any(|c| c.input_column == "sku" && c.category == SensitiveCategory::BusinessIdentifier));
    assert!(preview
        .remaining_columns
        .iter()
        .any(|c| c.input_column == "amount" && c.category == SensitiveCategory::TargetValue));
    assert!(preview
        .remaining_columns
        .iter()
        .any(|c| c.input_column == "mystery_ext_col"
            && c.category == SensitiveCategory::UnknownUnmappedColumn));
    assert!(preview
        .anonymization_disclaimer
        .contains("不能宣称已完全匿名"));

    // 空选择同样被拒绝
    let empty_err = validate_replace_selection(&plan, &[]).unwrap_err();
    assert_eq!(empty_err[0].classification, "empty_selection");
}
