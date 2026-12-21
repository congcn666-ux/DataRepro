//! D2-05 计算字段变化与允许项集成测试（覆盖 F08-T01）。

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use datarepro_core::contract::FieldType;
use datarepro_core::diff::{DiffItem, DiffKind};
use datarepro_core::lifecycle::RunOutcome;
use datarepro_core::rules::{
    compile_contract, AllowedChangeRule, AssertionSeverity, BusinessAssertionKind,
    BusinessAssertionSpec, CompareContract, DecimalSpec, FieldRuleSpec, IgnoredFieldRule,
    RoundingMode, TextNormalization,
};
use datarepro_core::tabular::CsvReadOptions;
use datarepro_infra::snapshot_merge::{merge_snapshots_streaming, DEFAULT_STREAM_BATCH_ROWS};
use datarepro_infra::snapshot_store::{SnapshotSide, SnapshotStore};
use uuid::Uuid;

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("datarepro_d2_05_{tag}_{}", Uuid::new_v4()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn build_contract(
    allowed_changes: Vec<AllowedChangeRule>,
    amount_tolerance: Option<&str>,
    assertions: Vec<BusinessAssertionSpec>,
) -> datarepro_core::rules::CompiledContract {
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
                    abs_tolerance: amount_tolerance.map(str::to_string),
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
            reason: "导出时间戳不参与业务比对".into(),
        }],
        allowed_changes,
        assertions,
        protected_target_fields: vec![],
    };
    compile_contract(&contract).expect("契约应编译成功")
}

/// F08-T01：同键 3 列变化 -> 1 个修改键 + 3 项字段变化；
/// 只批准其中 1 项且限定精确键作用域 -> 其余 2 项保留、不误伤前缀相邻键 SKU-10；
/// 全部批准后 -> modified_keys = 0、allowed_only_keys = 1。
#[test]
fn f08_t01_three_changed_fields_partial_approval_and_exact_key_scope() {
    let dir = temp_dir("f08_t01");
    let left_csv = dir.join("left.csv");
    let right_csv = dir.join("right.csv");

    // SKU-1：3 列变化（product_name、qty、amount）+ 1 忽略列（updated_at）
    // SKU-10：仅 product_name 变化（用于检验 key_scope = "SKU-1" 绝不前缀误伤 SKU-10）
    // SKU-2：完全一致（仅忽略列不同）
    fs::write(
        &left_csv,
        "sku,product_name,qty,unit_price,amount,updated_at\n\
         SKU-1,Widget-Old,10,5.00,50.00,2026-12-01T00:00:00Z\n\
         SKU-10,Accessory-Old,2,10.00,20.00,2026-12-01T00:00:00Z\n\
         SKU-2,Steady,4,3.00,12.00,2026-12-01T00:00:00Z\n",
    )
    .unwrap();
    fs::write(
        &right_csv,
        "sku,product_name,qty,unit_price,amount,updated_at\n\
         SKU-1,Widget-New,12,5.00,60.00,2026-12-02T00:00:00Z\n\
         SKU-10,Accessory-New,2,10.00,20.00,2026-12-02T00:00:00Z\n\
         SKU-2,Steady,4,3.00,12.00,2026-12-02T00:00:00Z\n",
    )
    .unwrap();

    // 场景 1：无允许项 -> SKU-1 占 1 个修改键和 3 条字段差异，SKU-10 占 1 个修改键和 1 条字段差异
    let compiled_none = build_contract(vec![], None, vec![]);
    let mut store = SnapshotStore::open(dir.join("snapshots.sqlite")).unwrap();
    let l1 = store
        .ingest_external_file(
            SnapshotSide::Left,
            &left_csv,
            &compiled_none,
            &CsvReadOptions::default(),
            None,
        )
        .unwrap();
    let r1 = store
        .ingest_external_file(
            SnapshotSide::Right,
            &right_csv,
            &compiled_none,
            &CsvReadOptions::default(),
            None,
        )
        .unwrap();

    let mut items_none: Vec<DiffItem> = Vec::new();
    let sum_none = merge_snapshots_streaming(
        &store,
        &l1.snapshot_id,
        &r1.snapshot_id,
        &compiled_none,
        DEFAULT_STREAM_BATCH_ROWS,
        |it| {
            items_none.push(it);
            Ok(())
        },
    )
    .unwrap();

    assert_eq!(sum_none.identical_keys, 1); // SKU-2
    assert_eq!(sum_none.modified_keys, 2); // SKU-1 + SKU-10
    assert_eq!(sum_none.modified_fields, 4); // SKU-1 (3) + SKU-10 (1)
    assert_eq!(sum_none.allowed_change_fields, 0);
    assert_eq!(sum_none.ignored_field_count, 1);
    assert_eq!(sum_none.ignored_field_comparisons, 3);
    assert_eq!(sum_none.derive_outcome(), RunOutcome::UnapprovedDifferences);

    let sku1_items: Vec<&DiffItem> = items_none
        .iter()
        .filter(|i| i.left_ordinals == vec![1])
        .collect();
    assert_eq!(sku1_items.len(), 3, "SKU-1 应精确产生 3 条字段级差异");
    assert!(sku1_items
        .iter()
        .all(|i| i.kind == DiffKind::Modified && i.right_ordinals == vec![1]));

    // 场景 2：只批准 SKU-1 的 product_name（其余 2 项保留，且不得误伤 SKU-10！）
    let compiled_partial = build_contract(
        vec![AllowedChangeRule {
            rule_id: "allow_sku1_name".into(),
            field: "product_name".into(),
            reason: "SKU-1 改名已由业务审批".into(),
            revision: 2,
            key_scope: Some("SKU-1".into()),
        }],
        None,
        vec![],
    );
    let mut items_partial = Vec::new();
    let sum_partial = merge_snapshots_streaming(
        &store,
        &l1.snapshot_id,
        &r1.snapshot_id,
        &compiled_partial,
        DEFAULT_STREAM_BATCH_ROWS,
        |it| {
            items_partial.push(it);
            Ok(())
        },
    )
    .unwrap();

    assert_eq!(sum_partial.modified_keys, 2);
    assert_eq!(sum_partial.allowed_only_keys, 0);
    assert_eq!(sum_partial.allowed_change_fields, 1);
    assert_eq!(sum_partial.modified_fields, 3); // SKU-1 余 2 项 + SKU-10 仍 1 项

    let sku1_allowed: Vec<&DiffItem> = items_partial
        .iter()
        .filter(|i| i.left_ordinals == vec![1] && i.kind == DiffKind::AllowedChange)
        .collect();
    assert_eq!(sku1_allowed.len(), 1);
    assert_eq!(
        sku1_allowed[0].matched_rule_id.as_deref(),
        Some("allow_sku1_name")
    );
    assert_eq!(sku1_allowed[0].left_value.as_deref(), Some("Widget-Old"));
    assert_eq!(sku1_allowed[0].right_value.as_deref(), Some("Widget-New"));

    let sku1_unapproved: Vec<&DiffItem> = items_partial
        .iter()
        .filter(|i| i.left_ordinals == vec![1] && i.kind == DiffKind::Modified)
        .collect();
    assert_eq!(
        sku1_unapproved.len(),
        2,
        "SKU-1 其余 2 列未批准变化必须保留"
    );

    let sku10_unapproved: Vec<&DiffItem> = items_partial
        .iter()
        .filter(|i| i.left_ordinals == vec![2] && i.kind == DiffKind::Modified)
        .collect();
    assert_eq!(
        sku10_unapproved.len(),
        1,
        "key_scope=SKU-1 不得通过子串匹配误伤 SKU-10"
    );

    // 场景 3：批准全部变更后，整体升格为 AllowedChangesOnly
    let compiled_all = build_contract(
        vec![
            AllowedChangeRule {
                rule_id: "allow_name".into(),
                field: "product_name".into(),
                reason: "名称更新".into(),
                revision: 3,
                key_scope: None,
            },
            AllowedChangeRule {
                rule_id: "allow_qty".into(),
                field: "qty".into(),
                reason: "数量口径调整".into(),
                revision: 3,
                key_scope: Some("SKU-1".into()),
            },
            AllowedChangeRule {
                rule_id: "allow_amount".into(),
                field: "amount".into(),
                reason: "金额联动调整".into(),
                revision: 3,
                key_scope: Some("SKU-1".into()),
            },
        ],
        None,
        vec![],
    );
    let sum_all = merge_snapshots_streaming(
        &store,
        &l1.snapshot_id,
        &r1.snapshot_id,
        &compiled_all,
        DEFAULT_STREAM_BATCH_ROWS,
        |_| Ok(()),
    )
    .unwrap();
    assert_eq!(sum_all.modified_keys, 0);
    assert_eq!(sum_all.allowed_only_keys, 2);
    assert_eq!(sum_all.allowed_change_fields, 4);
    assert_eq!(sum_all.derive_outcome(), RunOutcome::AllowedChangesOnly);

    let _ = fs::remove_dir_all(&dir);
}

/// 金额容差边界（0.01 闭区间放行、0.02 超限报错）+ 双侧同错独立业务断言阻断绿灯。
#[test]
fn decimal_tolerance_boundary_and_independent_both_side_assertion_failure() {
    let dir = temp_dir("tol_and_assertion");
    let left_csv = dir.join("left.csv");
    let right_csv = dir.join("right.csv");

    // K1：金额差正好等于容差 0.01（100.00 vs 100.01）-> 放行计入 tolerance_passed_fields
    // K2：金额差超过容差 0.02（100.00 vs 100.02）-> 报 Modified 保留原值
    fs::write(
        &left_csv,
        "sku,product_name,qty,unit_price,amount,updated_at\n\
         K1,Item1,10,10.00,100.00,t1\n\
         K2,Item2,10,10.00,100.00,t1\n",
    )
    .unwrap();
    fs::write(
        &right_csv,
        "sku,product_name,qty,unit_price,amount,updated_at\n\
         K1,Item1,10,10.00,100.01,t2\n\
         K2,Item2,10,10.00,100.02,t2\n",
    )
    .unwrap();

    let compiled_tol = build_contract(vec![], Some("0.01"), vec![]);
    let mut store = SnapshotStore::open(dir.join("snapshots.sqlite")).unwrap();
    let l = store
        .ingest_external_file(
            SnapshotSide::Left,
            &left_csv,
            &compiled_tol,
            &CsvReadOptions::default(),
            None,
        )
        .unwrap();
    let r = store
        .ingest_external_file(
            SnapshotSide::Right,
            &right_csv,
            &compiled_tol,
            &CsvReadOptions::default(),
            None,
        )
        .unwrap();

    let mut diff_items = Vec::new();
    let sum = merge_snapshots_streaming(
        &store,
        &l.snapshot_id,
        &r.snapshot_id,
        &compiled_tol,
        DEFAULT_STREAM_BATCH_ROWS,
        |it| {
            diff_items.push(it);
            Ok(())
        },
    )
    .unwrap();

    assert_eq!(sum.identical_keys, 1); // K1 在容差 0.01 内
    assert_eq!(sum.tolerance_passed_fields, 1);
    assert_eq!(sum.modified_keys, 1); // K2 差 0.02 超出容差
    assert_eq!(sum.modified_fields, 1);
    assert_eq!(diff_items.len(), 1);
    assert_eq!(diff_items[0].field.as_deref(), Some("amount"));
    assert_eq!(diff_items[0].left_value.as_deref(), Some("100.00"));
    assert_eq!(diff_items[0].right_value.as_deref(), Some("100.02"));

    // 双侧同错测试：两表完全一致，但 amount = 999.00 != qty * unit_price (10 * 10.00 = 100.00)
    let bad_both = dir.join("bad_both.csv");
    fs::write(
        &bad_both,
        "sku,product_name,qty,unit_price,amount,updated_at\n\
         K3,Item3,10,10.00,999.00,t1\n",
    )
    .unwrap();
    let compiled_assert = build_contract(
        vec![],
        None,
        vec![BusinessAssertionSpec {
            rule_id: "amt_eq_qty_price".into(),
            severity: AssertionSeverity::Blocking,
            check: BusinessAssertionKind::QtyTimesPriceEqualsAmount {
                qty_field: "qty".into(),
                unit_price_field: "unit_price".into(),
                amount_field: "amount".into(),
                tolerance: Some("0.01".into()),
            },
        }],
    );
    let bl = store
        .ingest_external_file(
            SnapshotSide::Left,
            &bad_both,
            &compiled_assert,
            &CsvReadOptions::default(),
            None,
        )
        .unwrap();
    let br = store
        .ingest_external_file(
            SnapshotSide::Right,
            &bad_both,
            &compiled_assert,
            &CsvReadOptions::default(),
            None,
        )
        .unwrap();

    let sum_bad = merge_snapshots_streaming(
        &store,
        &bl.snapshot_id,
        &br.snapshot_id,
        &compiled_assert,
        DEFAULT_STREAM_BATCH_ROWS,
        |_| Ok(()),
    )
    .unwrap();
    assert_eq!(sum_bad.identical_keys, 1);
    assert_eq!(sum_bad.modified_keys, 0);
    assert_eq!(sum_bad.left_blocking_assertion_failures, 1);
    assert_eq!(sum_bad.right_blocking_assertion_failures, 1);
    assert_eq!(
        sum_bad.derive_outcome(),
        RunOutcome::UnapprovedDifferences,
        "双侧同错触发阻塞性业务断言，绝不可判为 Identical"
    );

    let _ = fs::remove_dir_all(&dir);
}
