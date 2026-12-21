use datarepro_core::mapping::{
    suggest_field_mappings, CanonicalFieldDef, KeyUniquenessAnalyzer, MappingSuggestion,
    UniquenessStatus,
};
use datarepro_core::tabular::{CellRawValue, TabularRow};

fn make_row(logical: u64, sku: CellRawValue, warehouse: CellRawValue) -> TabularRow {
    TabularRow {
        logical_row: logical,
        physical_start_row: logical + 1,
        physical_end_row: logical + 1,
        is_blank_row: false,
        cells: vec![warehouse, sku],
    }
}

/// 验收用例 F03-T02：两列同时匹配同一别名 → 必须要求手工选择，不得自动覆盖。
#[test]
fn f03_t02_two_columns_matching_same_alias_require_manual_choice() {
    let catalog = vec![
        CanonicalFieldDef {
            canonical_name: "sku".to_string(),
            confirmed_aliases: vec!["商品编码".to_string(), "商品编号".to_string()],
        },
        CanonicalFieldDef {
            canonical_name: "amount".to_string(),
            confirmed_aliases: vec!["金额".to_string()],
        },
        CanonicalFieldDef {
            canonical_name: "qty".to_string(),
            confirmed_aliases: vec!["数量".to_string()],
        },
    ];

    let source_cols = vec![
        "商品编码".to_string(),
        "商品编号".to_string(),
        "金额".to_string(),
        "order_qty_total".to_string(),
    ];

    let report = suggest_field_mappings(&source_cols, &catalog);
    assert!(report.has_unresolved_conflicts);

    assert!(matches!(
        &report.suggestions[0],
        MappingSuggestion::RequiresManualChoice {
            canonical_name,
            candidate_columns,
            ..
        } if canonical_name == "sku" && candidate_columns == &vec!["商品编码".to_string(), "商品编号".to_string()]
    ));

    assert!(matches!(
        &report.suggestions[1],
        MappingSuggestion::ExactAlias {
            canonical_name,
            source_column,
            ..
        } if canonical_name == "amount" && source_column == "金额"
    ));

    assert!(matches!(
        &report.suggestions[2],
        MappingSuggestion::FuzzySuggestion {
            canonical_name,
            candidate_columns,
        } if canonical_name == "qty" && candidate_columns == &vec!["order_qty_total".to_string()]
    ));
}

#[test]
fn full_key_analysis_catches_duplicates_after_row_201_and_never_proves_empty_table() {
    let headers = vec!["warehouse".to_string(), "sku".to_string()];
    let keys = vec!["warehouse".to_string(), "sku".to_string()];

    // 1. 零数据行表不得显示唯一性已证实
    let empty_analyzer = KeyUniquenessAnalyzer::new(&headers, &keys).unwrap();
    let empty_report = empty_analyzer.finish(true);
    assert_eq!(empty_report.total_rows, 0);
    assert_eq!(
        empty_report.uniqueness_status,
        UniquenessStatus::EmptyTableNotProven
    );

    // 2. 前 200 行完全唯一，第 205 行出现与第 3 行相同的重复键，第 206 行出现无效空键
    let mut analyzer = KeyUniquenessAnalyzer::new(&headers, &keys).unwrap();
    for i in 1..=204 {
        analyzer.push_row(&make_row(
            i,
            CellRawValue::text(format!("SKU-{i:05}")),
            CellRawValue::text("WH-A"),
        ));
    }
    // 第 205 行重复第 3 行的复合键 (WH-A, SKU-00003)
    analyzer.push_row(&make_row(
        205,
        CellRawValue::text("SKU-00003"),
        CellRawValue::text("WH-A"),
    ));
    // 第 206 行空货号 -> 无效键
    analyzer.push_row(&make_row(
        206,
        CellRawValue::text(""),
        CellRawValue::text("WH-A"),
    ));

    let report = analyzer.finish(true);
    assert_eq!(report.total_rows, 206);
    assert_eq!(report.valid_key_rows, 205);
    assert_eq!(report.invalid_key_rows, 1);
    assert_eq!(report.duplicate_group_count, 1);
    assert_eq!(report.duplicate_row_count, 2);
    assert_eq!(
        report.uniqueness_status,
        UniquenessStatus::HasDuplicatesOrInvalidKeys
    );
    assert_eq!(
        report.duplicate_samples[0].sample_logical_rows,
        vec![3, 205]
    );
    // 确认遮盖样例不泄露原始货号明文
    assert!(!report.duplicate_samples[0].masked_key.contains("SKU-00003"));
    assert_eq!(report.invalid_samples[0].logical_row, 206);
}
