use std::fs;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use datarepro_core::profiler::{ProfileScope, PREVIEW_ROW_LIMIT};
use datarepro_core::tabular::CsvReadOptions;
use datarepro_infra::profiler_runner::{profile_csv_file, ProfileCache, ProfileMode};

fn temp_file(label: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "datarepro_d1_09_{}_{}.csv",
        label,
        std::process::id()
    ))
}

/// 验收用例 F03-T01：前 200 行均为整数货号，第 201 行首次出现文本货号（"00123"）
/// → 预览标为采样且未报混合类型，全量扫描标为 FullScan 且检出第 201 行混合类型与前导零风险。
#[test]
fn f03_t01_row_201_text_sku_detected_only_in_full_scan_and_preview_is_marked_sampled() {
    let path = temp_file("f03_t01");
    let mut csv = String::from("sku,order_date,amount\n");
    for i in 1..=200 {
        csv.push_str(&format!("{},2026-12-01,10.00\n", 1000 + i));
    }
    // 第 201 行首次出现前导零文本货号与歧义日期 03/04/2026
    csv.push_str("00123,03/04/2026,25.50\n");
    fs::write(&path, csv).unwrap();

    let mut cache = ProfileCache::default();
    let opts = CsvReadOptions::default();

    let (preview, hit1) = profile_csv_file(
        &path,
        &opts,
        ProfileMode::PreviewOnly,
        None,
        Some(&mut cache),
    )
    .unwrap();
    assert!(!hit1);
    assert_eq!(
        preview.scope,
        ProfileScope::SampledPreview {
            scanned_rows: PREVIEW_ROW_LIMIT,
            limit: PREVIEW_ROW_LIMIT
        }
    );
    assert!(!preview.scope.is_full());
    assert!(!preview.columns[0].has_mixed_types);
    assert_eq!(preview.columns[0].leading_zero_count, 0);
    assert_eq!(preview.columns[1].ambiguous_date_count, 0);

    let (full, hit2) =
        profile_csv_file(&path, &opts, ProfileMode::FullScan, None, Some(&mut cache)).unwrap();
    assert!(!hit2);
    assert_eq!(full.scope, ProfileScope::FullScan { scanned_rows: 201 });
    assert!(full.scope.is_full());
    assert!(full.columns[0].has_mixed_types);
    assert_eq!(full.columns[0].first_mixed_row, Some(201));
    assert_eq!(full.columns[0].leading_zero_count, 1);
    assert_eq!(full.columns[0].first_leading_zero_row, Some(201));
    assert_eq!(full.columns[1].ambiguous_date_count, 1);
    assert_eq!(full.columns[1].first_ambiguous_date_row, Some(201));
    // 确认遮盖样例不含真实货号明文 "00123"
    for sample in &full.columns[0].masked_risk_samples {
        assert!(!sample.masked_preview.contains("00123"));
    }

    // 相同内容+相同解析选项命中缓存
    let (_full_cached, hit3) =
        profile_csv_file(&path, &opts, ProfileMode::FullScan, None, Some(&mut cache)).unwrap();
    assert!(hit3);

    let _ = fs::remove_file(&path);
}

/// 验收用例 F03-T03：同名文件内容变化或解析选项变化 → 缓存自动失效，不复用旧统计；
/// 取消全量扫描 → 返回 PartialCancelled，绝不标为 FullScan 且不污染缓存。
#[test]
fn f03_t03_content_or_option_change_invalidates_cache_and_cancel_never_marks_full() {
    let path = temp_file("f03_t03");
    fs::write(&path, "sku,memo\n100,NULL\n101,ok\n").unwrap();

    let mut cache = ProfileCache::default();
    let opts_default = CsvReadOptions::default();

    let (r1, hit1) = profile_csv_file(
        &path,
        &opts_default,
        ProfileMode::FullScan,
        None,
        Some(&mut cache),
    )
    .unwrap();
    assert!(!hit1);
    assert_eq!(r1.columns[1].null_count, 0);

    // 1. 解析选项变化（启用 NULL 空值标记）→ 缓存未命中并得到新 null_count=1
    let opts_null = CsvReadOptions {
        null_markers: vec!["NULL".to_string()],
        ..Default::default()
    };
    let (r2, hit2) = profile_csv_file(
        &path,
        &opts_null,
        ProfileMode::FullScan,
        None,
        Some(&mut cache),
    )
    .unwrap();
    assert!(!hit2);
    assert_eq!(r2.columns[1].null_count, 1);

    // 2. 同名文件内容变化 → 缓存未命中并反映新行数
    fs::write(&path, "sku,memo\n100,NULL\n101,ok\n00123,extra\n").unwrap();
    let (r3, hit3) = profile_csv_file(
        &path,
        &opts_default,
        ProfileMode::FullScan,
        None,
        Some(&mut cache),
    )
    .unwrap();
    assert!(!hit3);
    assert_eq!(r3.scope, ProfileScope::FullScan { scanned_rows: 3 });
    assert_eq!(r3.columns[0].leading_zero_count, 1);

    // 3. 取消全量扫描 → 必须标记 PartialCancelled，不能标记 FullScan，也不能写入缓存
    let cancel_flag = AtomicBool::new(true);
    let path_cancel = temp_file("f03_cancel");
    fs::write(&path_cancel, "sku,memo\n100,a\n101,b\n").unwrap();
    let (r_cancel, _) = profile_csv_file(
        &path_cancel,
        &opts_default,
        ProfileMode::FullScan,
        Some(&cancel_flag),
        Some(&mut cache),
    )
    .unwrap();
    assert!(!r_cancel.scope.is_full());
    assert!(matches!(
        r_cancel.scope,
        ProfileScope::PartialCancelled { .. }
    ));

    // 取消后未取消再次扫描应得到完整扫描结果而非误用取消结果
    let (r_after_cancel, hit_after) = profile_csv_file(
        &path_cancel,
        &opts_default,
        ProfileMode::FullScan,
        None,
        Some(&mut cache),
    )
    .unwrap();
    assert!(!hit_after);
    assert_eq!(
        r_after_cancel.scope,
        ProfileScope::FullScan { scanned_rows: 2 }
    );

    let _ = fs::remove_file(&path);
    let _ = fs::remove_file(&path_cancel);
}
