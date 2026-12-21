use std::collections::BTreeMap;

use datarepro_core::canonical::{CanonicalValue, CompositeKey};
use datarepro_core::contract::FieldType;
use datarepro_core::diff::{
    merge_sorted_key_groups, DiffKind, InvalidKeyRecord, KeyGroup, MergeRecord,
};
use datarepro_core::lifecycle::RunOutcome;
use datarepro_core::rules::{compile_contract, CompareContract, FieldRuleSpec, TextNormalization};

fn simple_contract() -> datarepro_core::rules::CompiledContract {
    let mut map = BTreeMap::new();
    map.insert("sku".into(), "sku".into());
    map.insert("qty".into(), "qty".into());
    compile_contract(&CompareContract {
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
        ],
        business_keys: vec!["sku".into()],
        ignored_fields: vec![],
        allowed_changes: vec![],
        assertions: vec![],
        protected_target_fields: vec![],
    })
    .unwrap()
}

fn make_rec(ordinal: u64, sku: &str, qty: i64) -> MergeRecord {
    let mut canonical = BTreeMap::new();
    canonical.insert("sku".into(), CanonicalValue::Text(sku.into()));
    canonical.insert("qty".into(), CanonicalValue::Integer(qty));
    let mut raw = BTreeMap::new();
    raw.insert("sku".into(), sku.into());
    raw.insert("qty".into(), qty.to_string());
    let key = CompositeKey::build(&["sku".into()], &canonical).unwrap();
    MergeRecord {
        ordinal,
        key_token: key.token,
        canonical_fields: canonical,
        raw_fields: raw,
    }
}

/// 验收用例 F08-T03 & E04：一侧同键 2 行、另一侧 1 行 → 1 组歧义、保留双方 3 行引用、
/// 新增与缺失均为 0；无效空键单列；双侧严格行数守恒。
#[test]
fn f08_t03_e04_two_vs_one_duplicate_key_isolates_three_rows_and_preserves_conservation() {
    let compiled = simple_contract();

    let l1 = make_rec(1, "00123", 10);
    let l2 = make_rec(2, "00123", 20);
    let l3 = make_rec(3, "P0001", 5);
    let r1 = make_rec(1, "00123", 10);
    let r2 = make_rec(2, "P0001", 5);

    let mut left_groups = vec![
        KeyGroup {
            key_token: l1.key_token.clone(),
            records: vec![l1, l2],
        },
        KeyGroup {
            key_token: l3.key_token.clone(),
            records: vec![l3],
        },
    ];
    left_groups.sort_by(|a, b| a.key_token.cmp(&b.key_token));

    let mut right_groups = vec![
        KeyGroup {
            key_token: r1.key_token.clone(),
            records: vec![r1],
        },
        KeyGroup {
            key_token: r2.key_token.clone(),
            records: vec![r2],
        },
    ];
    right_groups.sort_by(|a, b| a.key_token.cmp(&b.key_token));

    let left_invalid = vec![InvalidKeyRecord {
        ordinal: 4,
        error: "业务键 sku 为空".into(),
    }];

    let mut emitted = Vec::new();
    let summary = merge_sorted_key_groups(
        left_groups.into_iter().map(Ok::<_, ()>),
        right_groups.into_iter().map(Ok::<_, ()>),
        &left_invalid,
        &[],
        1, // 模拟左侧 1 条独立规则违规，验证与不可比项分开计数
        0,
        &compiled,
        |item| {
            emitted.push(item);
            Ok(())
        },
    )
    .unwrap();

    // 行数守恒校验
    summary.verify_row_conservation().unwrap();
    assert_eq!(summary.left_total_rows, 4); // 1 identical + 2 ambiguous + 1 invalid
    assert_eq!(summary.right_total_rows, 2); // 1 identical + 1 ambiguous
    assert_eq!(summary.identical_keys, 1);
    assert_eq!(summary.ambiguous_groups, 1);
    assert_eq!(summary.ambiguous_left_rows, 2);
    assert_eq!(summary.ambiguous_right_rows, 1);
    assert_eq!(summary.missing_keys, 0);
    assert_eq!(summary.added_keys, 0);
    assert_eq!(summary.left_invalid_key_rows, 1);
    assert_eq!(summary.left_blocking_assertion_failures, 1);
    assert_eq!(summary.derive_outcome(), RunOutcome::Inconclusive);

    let amb = emitted
        .iter()
        .find(|d| d.kind == DiffKind::AmbiguousGroup)
        .expect("must emit AmbiguousGroup");
    assert_eq!(amb.left_ordinals, vec![1, 2]);
    assert_eq!(amb.right_ordinals, vec![1]);
}
