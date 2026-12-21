//! D2-06 持久化差异与游标分页查询集成测试。

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;

use datarepro_core::contract::FieldType;
use datarepro_core::diff::DiffKind;
use datarepro_core::lifecycle::RunOutcome;
use datarepro_core::rules::{
    compile_contract, CompareContract, DecimalSpec, FieldRuleSpec, RoundingMode, TextNormalization,
};
use datarepro_core::tabular::CsvReadOptions;
use datarepro_infra::diff_store::{
    DiffQueryFilter, DiffStore, DiffStoreError, DEFAULT_DIFF_PAGE_SIZE, MAX_DIFF_PAGE_SIZE,
};
use datarepro_infra::snapshot_store::{SnapshotSide, SnapshotStore};
use uuid::Uuid;

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("datarepro_d2_06_{tag}_{}", Uuid::new_v4()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn test_contract() -> datarepro_core::rules::CompiledContract {
    let mut map = BTreeMap::new();
    for col in ["sku", "qty", "amount"] {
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
    compile_contract(&contract).expect("契约应编译成功")
}

/// 501 项差异：
/// - 默认 100 条（6 页：100+100+100+100+100+1）遍历与最大 500 条（2 页：500+1）遍历
/// - 集合严格无重漏、每条 ID 严格一致
/// - 筛选过滤后同项 ID 不变
/// - 更改筛选条件不能沿用其他查询游标
#[test]
fn paginate_501_items_with_default_100_and_max_500_and_reject_cross_filter_cursor() {
    let dir = temp_dir("501_items");
    let left_csv = dir.join("left.csv");
    let right_csv = dir.join("right.csv");

    // 构造精确 501 条差异项：
    // - 200 个修改键（每个仅改 amount -> 200 条 Modified）
    // - 100 个修改键（每个改 qty 和 amount -> 200 条 Modified）
    // - 51 个仅左侧键（51 条 Missing）
    // - 50 个仅右侧键（50 条 Added）
    // 合计 200 + 200 + 51 + 50 = 501 条差异项，另加 20 条完全一致行
    let mut left_buf = String::from("sku,qty,amount\n");
    let mut right_buf = String::from("sku,qty,amount\n");

    for i in 0..20 {
        left_buf.push_str(&format!("SAME-{i:04},10,100.00\n"));
        right_buf.push_str(&format!("SAME-{i:04},10,100.00\n"));
    }
    for i in 0..200 {
        left_buf.push_str(&format!("MOD1-{i:04},5,10.00\n"));
        right_buf.push_str(&format!("MOD1-{i:04},5,12.00\n"));
    }
    for i in 0..100 {
        left_buf.push_str(&format!("MOD2-{i:04},5,10.00\n"));
        right_buf.push_str(&format!("MOD2-{i:04},6,15.00\n"));
    }
    for i in 0..51 {
        left_buf.push_str(&format!("MISS-{i:04},1,1.00\n"));
    }
    for i in 0..50 {
        right_buf.push_str(&format!("ADD-{i:04},1,1.00\n"));
    }

    fs::write(&left_csv, left_buf).unwrap();
    fs::write(&right_csv, right_buf).unwrap();

    let compiled = test_contract();
    let mut snap_store = SnapshotStore::open(dir.join("snapshots.sqlite")).unwrap();
    let left_snap = snap_store
        .ingest_external_file(
            SnapshotSide::Left,
            &left_csv,
            &compiled,
            &CsvReadOptions::default(),
            None,
        )
        .unwrap();
    let right_snap = snap_store
        .ingest_external_file(
            SnapshotSide::Right,
            &right_csv,
            &compiled,
            &CsvReadOptions::default(),
            None,
        )
        .unwrap();

    let diffs_db = dir.join("diffs.sqlite");
    let mut diff_store = DiffStore::open(&diffs_db).unwrap();
    let run = diff_store
        .execute_and_persist_from_snapshots(
            &snap_store,
            "run_501",
            &left_snap.snapshot_id,
            &right_snap.snapshot_id,
            &compiled,
        )
        .unwrap();

    assert_eq!(run.total_diff_items, 501);
    assert_eq!(run.outcome, RunOutcome::UnapprovedDifferences);
    assert_eq!(run.summary.left_total_rows, 20 + 200 + 100 + 51);
    assert_eq!(run.summary.right_total_rows, 20 + 200 + 100 + 50);
    assert_eq!(run.summary.identical_keys, 20);
    assert_eq!(run.summary.modified_keys, 300);
    assert_eq!(run.summary.modified_fields, 400);
    assert_eq!(run.summary.missing_keys, 51);
    assert_eq!(run.summary.added_keys, 50);
    run.summary.verify_row_conservation().unwrap();

    // 重新打开数据库验证持久化完整性
    drop(diff_store);
    let diff_store = DiffStore::open(&diffs_db).unwrap();
    let loaded = diff_store.get_diff_run("run_501").unwrap().unwrap();
    assert_eq!(loaded, run);

    // 1. 按默认 100 条完整遍历
    let empty_filter = DiffQueryFilter::default();
    let mut ids_100 = Vec::new();
    let mut page_sizes_100 = Vec::new();
    let mut cursor: Option<String> = None;
    let mut first_page_cursor_unfiltered = None;
    loop {
        let page = diff_store
            .query_diffs("run_501", &empty_filter, cursor.as_deref(), None)
            .unwrap();
        assert_eq!(page.page_size, DEFAULT_DIFF_PAGE_SIZE);
        assert_eq!(page.total_matched, 501);
        page_sizes_100.push(page.items.len());
        if first_page_cursor_unfiltered.is_none() {
            first_page_cursor_unfiltered = page.next_cursor.clone();
        }
        for it in page.items {
            ids_100.push((it.diff_id, it.kind, it.key_token, it.field));
        }
        if !page.has_more {
            assert!(page.next_cursor.is_none());
            break;
        }
        cursor = page.next_cursor;
    }
    assert_eq!(page_sizes_100, vec![100, 100, 100, 100, 100, 1]);
    assert_eq!(ids_100.len(), 501);
    let unique_100: BTreeSet<&str> = ids_100.iter().map(|t| t.0.as_str()).collect();
    assert_eq!(unique_100.len(), 501, "默认 100 条遍历不得重复或遗漏");

    // 2. 按最大 500 条完整遍历，验证同项 ID 与顺序完全一致
    let mut ids_500 = Vec::new();
    let mut page_sizes_500 = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let page = diff_store
            .query_diffs(
                "run_501",
                &empty_filter,
                cursor.as_deref(),
                Some(MAX_DIFF_PAGE_SIZE),
            )
            .unwrap();
        assert_eq!(page.page_size, MAX_DIFF_PAGE_SIZE);
        assert_eq!(page.total_matched, 501);
        page_sizes_500.push(page.items.len());
        for it in page.items {
            ids_500.push((it.diff_id, it.kind, it.key_token, it.field));
        }
        if !page.has_more {
            break;
        }
        cursor = page.next_cursor;
    }
    assert_eq!(page_sizes_500, vec![500, 1]);
    assert_eq!(
        ids_100, ids_500,
        "100 条与 500 条遍历结果与 diff_id 必须完全一致"
    );

    // 3. 越界分页大小被拒绝
    assert!(matches!(
        diff_store.query_diffs("run_501", &empty_filter, None, Some(0)),
        Err(DiffStoreError::InvalidPageSize(0))
    ));
    assert!(matches!(
        diff_store.query_diffs("run_501", &empty_filter, None, Some(501)),
        Err(DiffStoreError::InvalidPageSize(501))
    ));

    // 4. 类别/字段/键筛选后同项 diff_id 不变
    let qty_filter = DiffQueryFilter {
        kinds: Some(vec![DiffKind::Modified]),
        field: Some("qty".into()),
        key_query: None,
    };
    let qty_page = diff_store
        .query_diffs("run_501", &qty_filter, None, Some(200))
        .unwrap();
    assert_eq!(qty_page.total_matched, 100);
    assert_eq!(qty_page.items.len(), 100);
    assert!(!qty_page.has_more);

    let full_id_map: BTreeMap<(DiffKind, String, Option<String>), String> = ids_100
        .iter()
        .map(|(id, k, kt, f)| ((*k, kt.clone(), f.clone()), id.clone()))
        .collect();
    for item in &qty_page.items {
        let expected_id = full_id_map
            .get(&(item.kind, item.key_token.clone(), item.field.clone()))
            .unwrap();
        assert_eq!(
            &item.diff_id, expected_id,
            "筛选后的差异项 diff_id 必须与全量查询完全一致"
        );
    }

    // 键筛选验证
    let key_filter = DiffQueryFilter {
        kinds: None,
        field: None,
        key_query: Some("MOD2-0042".into()),
    };
    let key_page = diff_store
        .query_diffs("run_501", &key_filter, None, Some(10))
        .unwrap();
    assert_eq!(key_page.total_matched, 2); // qty + amount
    assert_eq!(key_page.items.len(), 2);

    // 5. 更改筛选条件不能沿用其他查询游标
    let stale_cursor = first_page_cursor_unfiltered.as_deref().unwrap();
    let mismatch_err = diff_store
        .query_diffs("run_501", &qty_filter, Some(stale_cursor), Some(100))
        .unwrap_err();
    assert!(matches!(mismatch_err, DiffStoreError::CursorFilterMismatch));

    let bad_cursor_err = diff_store
        .query_diffs("run_501", &empty_filter, Some("tampered-cursor"), Some(100))
        .unwrap_err();
    assert!(matches!(bad_cursor_err, DiffStoreError::InvalidCursor(_)));

    // 6. 单项 ID 精确反查
    let first_id = &ids_100[0].0;
    let by_id = diff_store
        .get_diff_item_by_id("run_501", first_id)
        .unwrap()
        .unwrap();
    assert_eq!(&by_id.diff_id, first_id);

    let _ = fs::remove_dir_all(&dir);
}
