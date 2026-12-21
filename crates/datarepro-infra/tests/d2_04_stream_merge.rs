//! D2-04 按稳定键序归并快照集成测试（覆盖 F08-T02）。

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use datarepro_core::contract::FieldType;
use datarepro_core::diff::{DiffItem, DiffKind};
use datarepro_core::lifecycle::RunOutcome;
use datarepro_core::rules::{
    compile_contract, CompareContract, DecimalSpec, FieldRuleSpec, IgnoredFieldRule, RoundingMode,
    TextNormalization,
};
use datarepro_core::tabular::CsvReadOptions;
use datarepro_infra::snapshot_merge::{
    explain_stream_query_plan, merge_snapshots_streaming, SnapshotMergeError,
    DEFAULT_STREAM_BATCH_ROWS,
};
use datarepro_infra::snapshot_store::{SnapshotSide, SnapshotStore};
use uuid::Uuid;

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("datarepro_d2_04_{tag}_{}", Uuid::new_v4()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn s0_contract() -> datarepro_core::rules::CompiledContract {
    let mut left_map = BTreeMap::new();
    left_map.insert("sku".into(), "sku".into());
    left_map.insert("product_name".into(), "product_name".into());
    left_map.insert("qty".into(), "qty".into());
    left_map.insert("unit_price".into(), "unit_price".into());
    left_map.insert("amount".into(), "amount".into());
    left_map.insert("updated_at".into(), "updated_at".into());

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
    compile_contract(&contract).expect("S0 契约应编译成功")
}

fn simple_contract() -> datarepro_core::rules::CompiledContract {
    let mut map = BTreeMap::new();
    map.insert("sku".into(), "sku".into());
    map.insert("amount".into(), "amount".into());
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
        ignored_fields: vec![],
        allowed_changes: vec![],
        assertions: vec![],
        protected_target_fields: vec![],
    };
    compile_contract(&contract).expect("简单契约应编译成功")
}

#[test]
fn f08_t02_s0_reordered_rows_produce_zero_diff_via_index_stream() {
    let dir = temp_dir("s0_reorder");
    let workspace_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    let s0_left = workspace_root.join("tests/fixtures/synthetic/s0/s0_left.csv");
    let s0_right = workspace_root.join("tests/fixtures/synthetic/s0/s0_right_reordered.csv");
    assert!(s0_left.exists(), "缺少 S0 左表: {}", s0_left.display());
    assert!(s0_right.exists(), "缺少 S0 右表: {}", s0_right.display());

    // 再生成一份额外交错打乱行序的 S0 右表，验证任意打乱行序都得到完全一致结果
    let raw_right = fs::read_to_string(&s0_right).unwrap();
    let mut lines = raw_right.lines();
    let header = lines.next().unwrap();
    let mut body: Vec<&str> = lines.collect();
    for i in (0..body.len().saturating_sub(1)).step_by(2) {
        body.swap(i, i + 1);
    }
    let shuffled_right = dir.join("s0_right_shuffled.csv");
    let mut content = String::from(header);
    content.push('\n');
    for line in &body {
        content.push_str(line);
        content.push('\n');
    }
    fs::write(&shuffled_right, content).unwrap();

    let compiled = s0_contract();
    let mut store = SnapshotStore::open(dir.join("snapshots.sqlite")).unwrap();

    // 验证查询计划真正走 idx_snapshot_records_key 索引且无全表临时 B-Tree 排序
    let plan_first = explain_stream_query_plan(store.connection(), false).unwrap();
    let plan_next = explain_stream_query_plan(store.connection(), true).unwrap();
    assert!(
        plan_first
            .iter()
            .any(|p| p.contains("idx_snapshot_records_key")),
        "首批流式查询未走索引: {plan_first:?}"
    );
    assert!(
        plan_next
            .iter()
            .any(|p| p.contains("idx_snapshot_records_key")),
        "后续键集分页查询未走索引: {plan_next:?}"
    );
    assert!(
        !plan_first.iter().any(|p| p.contains("TEMP B-TREE")),
        "首批查询不应触发临时排序: {plan_first:?}"
    );
    assert!(
        !plan_next.iter().any(|p| p.contains("TEMP B-TREE")),
        "键集分页查询不应触发临时排序: {plan_next:?}"
    );

    let left = store
        .ingest_external_file(
            SnapshotSide::Left,
            &s0_left,
            &compiled,
            &CsvReadOptions::default(),
            None,
        )
        .unwrap();
    let right_reordered = store
        .ingest_external_file(
            SnapshotSide::Right,
            &s0_right,
            &compiled,
            &CsvReadOptions::default(),
            None,
        )
        .unwrap();
    let right_shuffled = store
        .ingest_external_file(
            SnapshotSide::Right,
            &shuffled_right,
            &compiled,
            &CsvReadOptions::default(),
            None,
        )
        .unwrap();

    // 刻意用极小 batch_size = 3 验证跨多批次流式归并无截断、无漏行
    for right_id in [&right_reordered.snapshot_id, &right_shuffled.snapshot_id] {
        let mut items = Vec::new();
        let summary =
            merge_snapshots_streaming(&store, &left.snapshot_id, right_id, &compiled, 3, |item| {
                items.push(item);
                Ok(())
            })
            .unwrap();

        assert_eq!(summary.left_total_rows, 10);
        assert_eq!(summary.right_total_rows, 10);
        assert_eq!(summary.identical_keys, 10);
        assert_eq!(summary.modified_keys, 0);
        assert_eq!(summary.missing_keys, 0);
        assert_eq!(summary.added_keys, 0);
        assert_eq!(summary.ambiguous_groups, 0);
        assert_eq!(summary.ignored_field_count, 1);
        assert!(items.is_empty());
        assert_eq!(summary.derive_outcome(), RunOutcome::Identical);
    }

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn swap_left_and_right_preserves_symmetry_and_cross_batch_duplicate_groups() {
    let dir = temp_dir("symmetry");
    let left_csv = dir.join("left.csv");
    let right_csv = dir.join("right.csv");

    // 涵盖：完全一致、修改、仅左侧（缺失）、仅右侧（新增）、重复键（跨极小批次=2）、无效空键
    fs::write(
        &left_csv,
        "sku,amount\n001,10.00\n002,20.00\n003,30.00\n004,40.00\n004,41.00\n004,42.00\n,99.00\n",
    )
    .unwrap();
    fs::write(
        &right_csv,
        "sku,amount\n005,50.00\n004,40.00\n002,25.00\n001,10.00\n",
    )
    .unwrap();

    let compiled = simple_contract();
    let mut store = SnapshotStore::open(dir.join("snapshots.sqlite")).unwrap();
    let snap_a = store
        .ingest_external_file(
            SnapshotSide::Left,
            &left_csv,
            &compiled,
            &CsvReadOptions::default(),
            None,
        )
        .unwrap();
    let snap_b = store
        .ingest_external_file(
            SnapshotSide::Right,
            &right_csv,
            &compiled,
            &CsvReadOptions::default(),
            None,
        )
        .unwrap();

    // 使用极小 batch_size = 2，强制让 3 条重复的 004 跨越批次边界
    let mut ab_items: Vec<DiffItem> = Vec::new();
    let ab = merge_snapshots_streaming(
        &store,
        &snap_a.snapshot_id,
        &snap_b.snapshot_id,
        &compiled,
        2,
        |item| {
            ab_items.push(item);
            Ok(())
        },
    )
    .unwrap();

    let mut ba_items: Vec<DiffItem> = Vec::new();
    let ba = merge_snapshots_streaming(
        &store,
        &snap_b.snapshot_id,
        &snap_a.snapshot_id,
        &compiled,
        2,
        |item| {
            ba_items.push(item);
            Ok(())
        },
    )
    .unwrap();

    // 正向 A -> B 计数
    assert_eq!(ab.left_total_rows, 7);
    assert_eq!(ab.right_total_rows, 4);
    assert_eq!(ab.identical_keys, 1); // 001
    assert_eq!(ab.modified_keys, 1); // 002
    assert_eq!(ab.missing_keys, 1); // 003
    assert_eq!(ab.added_keys, 1); // 005
    assert_eq!(ab.ambiguous_groups, 1); // 004（左 3 条，右 1 条，跨批聚合完整！）
    assert_eq!(ab.ambiguous_left_rows, 3);
    assert_eq!(ab.ambiguous_right_rows, 1);
    assert_eq!(ab.left_invalid_key_rows, 1);
    assert_eq!(ab.right_invalid_key_rows, 0);

    // 反向 B -> A 严格对称
    assert_eq!(ba.left_total_rows, ab.right_total_rows);
    assert_eq!(ba.right_total_rows, ab.left_total_rows);
    assert_eq!(ba.identical_keys, ab.identical_keys);
    assert_eq!(ba.modified_keys, ab.modified_keys);
    assert_eq!(ba.missing_keys, ab.added_keys);
    assert_eq!(ba.added_keys, ab.missing_keys);
    assert_eq!(ba.ambiguous_groups, ab.ambiguous_groups);
    assert_eq!(ba.ambiguous_left_rows, ab.ambiguous_right_rows);
    assert_eq!(ba.ambiguous_right_rows, ab.ambiguous_left_rows);
    assert_eq!(ba.left_invalid_key_rows, ab.right_invalid_key_rows);
    assert_eq!(ba.right_invalid_key_rows, ab.left_invalid_key_rows);

    // 修改项的值对换
    let ab_mod = ab_items
        .iter()
        .find(|i| i.kind == DiffKind::Modified)
        .unwrap();
    let ba_mod = ba_items
        .iter()
        .find(|i| i.kind == DiffKind::Modified)
        .unwrap();
    assert_eq!(ab_mod.left_value, ba_mod.right_value);
    assert_eq!(ab_mod.right_value, ba_mod.left_value);

    // 跨批重复组保留全部 3+1 条记录引用
    let ab_amb = ab_items
        .iter()
        .find(|i| i.kind == DiffKind::AmbiguousGroup)
        .unwrap();
    assert_eq!(ab_amb.left_ordinals.len(), 3);
    assert_eq!(ab_amb.right_ordinals.len(), 1);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn empty_vs_nonempty_and_empty_vs_empty_directions_are_exact() {
    let dir = temp_dir("empty_compare");
    let empty_csv = dir.join("empty.csv");
    let nonempty_csv = dir.join("nonempty.csv");

    fs::write(&empty_csv, "sku,amount\n").unwrap();
    fs::write(&nonempty_csv, "sku,amount\nA01,10.00\nA02,20.00\n").unwrap();

    let compiled = simple_contract();
    let mut store = SnapshotStore::open(dir.join("snapshots.sqlite")).unwrap();
    let snap_empty = store
        .ingest_external_file(
            SnapshotSide::Left,
            &empty_csv,
            &compiled,
            &CsvReadOptions::default(),
            None,
        )
        .unwrap();
    let snap_nonempty = store
        .ingest_external_file(
            SnapshotSide::Right,
            &nonempty_csv,
            &compiled,
            &CsvReadOptions::default(),
            None,
        )
        .unwrap();

    // 空 vs 非空 -> 只有 2 条新增，0 缺失
    let mut items_ea = Vec::new();
    let ea = merge_snapshots_streaming(
        &store,
        &snap_empty.snapshot_id,
        &snap_nonempty.snapshot_id,
        &compiled,
        DEFAULT_STREAM_BATCH_ROWS,
        |i| {
            items_ea.push(i);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(ea.left_total_rows, 0);
    assert_eq!(ea.right_total_rows, 2);
    assert_eq!(ea.added_keys, 2);
    assert_eq!(ea.missing_keys, 0);
    assert!(items_ea.iter().all(|i| i.kind == DiffKind::Added));

    // 非空 vs 空 -> 只有 2 条缺失，0 新增
    let mut items_ne = Vec::new();
    let ne = merge_snapshots_streaming(
        &store,
        &snap_nonempty.snapshot_id,
        &snap_empty.snapshot_id,
        &compiled,
        DEFAULT_STREAM_BATCH_ROWS,
        |i| {
            items_ne.push(i);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(ne.left_total_rows, 2);
    assert_eq!(ne.right_total_rows, 0);
    assert_eq!(ne.missing_keys, 2);
    assert_eq!(ne.added_keys, 0);
    assert!(items_ne.iter().all(|i| i.kind == DiffKind::Missing));

    // 空 vs 空 -> Identical，所有计数为 0
    let ee = merge_snapshots_streaming(
        &store,
        &snap_empty.snapshot_id,
        &snap_empty.snapshot_id,
        &compiled,
        DEFAULT_STREAM_BATCH_ROWS,
        |_| Ok(()),
    )
    .unwrap();
    assert_eq!(ee.left_total_rows, 0);
    assert_eq!(ee.right_total_rows, 0);
    assert_eq!(ee.derive_outcome(), RunOutcome::Identical);

    // 不存在的快照被明确拒绝
    let missing_err = merge_snapshots_streaming(
        &store,
        "snap_missing",
        &snap_empty.snapshot_id,
        &compiled,
        DEFAULT_STREAM_BATCH_ROWS,
        |_| Ok(()),
    )
    .unwrap_err();
    assert!(matches!(
        missing_err,
        SnapshotMergeError::SnapshotNotFound(_)
    ));

    let _ = fs::remove_dir_all(&dir);
}
