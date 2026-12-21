use std::fs;
use std::path::PathBuf;

use datarepro_core::tabular::{CellRawValue, CsvReadOptions};
use datarepro_infra::csv_reader::{CsvReadError, CsvStreamReader};

fn temp_file(label: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "datarepro_d1_06_{}_{}.csv",
        label,
        std::process::id()
    ))
}

/// 验收用例 F02-T01：带 UTF-8 BOM 且字段内含引号、逗号与跨行换行的 CSV
/// → 逻辑记录数、原物理行区间及前导零 00123 均准确保留。
#[test]
fn f02_t01_bom_quoted_commas_multiline_csv_tracks_logical_and_physical_spans() {
    let path = temp_file("f02_t01");
    let content = concat!(
        "\u{feff}sku,note,amount\r\n",
        "00123,\"含逗号,与\"\"引号\"\"\",125.00\r\n",
        "123,\"第一行\r\n第二行\n第三行\",495.00\r\n",
        "P0003,\"\",0.00\r\n"
    );
    fs::write(&path, content.as_bytes()).unwrap();

    let mut reader = CsvStreamReader::open_path(&path, CsvReadOptions::default()).unwrap();
    assert!(reader.header().has_utf8_bom);
    assert_eq!(reader.header().columns, vec!["sku", "note", "amount"]);
    assert_eq!(reader.header().header_physical_start_row, 1);

    let r1 = reader.next_row().unwrap().expect("row 1");
    assert_eq!(r1.logical_row, 1);
    assert_eq!(r1.physical_start_row, 2);
    assert_eq!(r1.physical_end_row, 2);
    // 00123 必须保持文本，绝不转成数字
    assert_eq!(r1.cells[0], CellRawValue::text("00123"));
    assert_eq!(r1.cells[1], CellRawValue::text("含逗号,与\"引号\""));

    let r2 = reader.next_row().unwrap().expect("row 2");
    assert_eq!(r2.logical_row, 2);
    assert_eq!(r2.physical_start_row, 3);
    assert_eq!(r2.physical_end_row, 5);
    assert_eq!(r2.cells[0], CellRawValue::text("123"));
    assert_eq!(r2.cells[1], CellRawValue::text("第一行\r\n第二行\n第三行"));

    let r3 = reader.next_row().unwrap().expect("row 3");
    assert_eq!(r3.logical_row, 3);
    assert_eq!(r3.physical_start_row, 6);
    assert_eq!(r3.physical_end_row, 6);
    // 空字段默认空文本而非 Null
    assert_eq!(r3.cells[1], CellRawValue::text(""));
    assert!(!r3.cells[1].is_null());

    assert!(reader.next_row().unwrap().is_none());
    let _ = fs::remove_file(&path);
}

#[test]
fn csv_explicit_null_markers_distinguish_null_from_empty_text() {
    let path = temp_file("null_markers");
    fs::write(&path, "sku,memo\n00123,\n123,NULL\n").unwrap();

    let opts = CsvReadOptions {
        null_markers: vec!["NULL".to_string()],
        ..Default::default()
    };
    let mut reader = CsvStreamReader::open_path(&path, opts).unwrap();

    let r1 = reader.next_row().unwrap().unwrap();
    assert_eq!(r1.cells[1], CellRawValue::text(""));
    let r2 = reader.next_row().unwrap().unwrap();
    assert_eq!(r2.cells[1], CellRawValue::Null);

    let _ = fs::remove_file(&path);
}

#[test]
fn csv_reports_exact_location_for_invalid_utf8_duplicate_header_and_column_mismatch() {
    // 1. 重复表头
    let dup_path = temp_file("dup_hdr");
    fs::write(&dup_path, "sku,qty,sku\n123,1,123\n").unwrap();
    let dup_err = CsvStreamReader::open_path(&dup_path, CsvReadOptions::default())
        .err()
        .expect("duplicate header must fail");
    assert!(matches!(
        dup_err,
        CsvReadError::DuplicateHeader {
            ref name,
            column_index: 3,
            physical_row: 1
        } if name == "sku"
    ));
    let _ = fs::remove_file(&dup_path);

    // 2. 缺列报告具体逻辑行与物理行
    let short_path = temp_file("short_row");
    fs::write(
        &short_path,
        "sku,name,amount\n00123,Ok,10.00\n123,OnlyTwo\n",
    )
    .unwrap();
    let mut reader = CsvStreamReader::open_path(&short_path, CsvReadOptions::default()).unwrap();
    assert!(reader.next_row().unwrap().is_some());
    let mismatch = reader.next_row().expect_err("short row must fail");
    assert!(matches!(
        mismatch,
        CsvReadError::ColumnCountMismatch {
            logical_row: 2,
            physical_start_row: 3,
            physical_end_row: 3,
            expected: 3,
            actual: 2
        }
    ));
    let _ = fs::remove_file(&short_path);

    // 3. 非法 UTF-8 编码报告行与列位置
    let bad_utf8_path = temp_file("bad_utf8");
    let mut bytes = b"sku,name\n00123,".to_vec();
    bytes.extend_from_slice(&[0xFF, 0xFE, b'\n']);
    fs::write(&bad_utf8_path, &bytes).unwrap();
    let mut reader = CsvStreamReader::open_path(&bad_utf8_path, CsvReadOptions::default()).unwrap();
    let utf8_err = reader.next_row().expect_err("invalid utf-8 must fail");
    assert!(matches!(
        utf8_err,
        CsvReadError::InvalidUtf8 {
            logical_row: 1,
            physical_start_row: 2,
            column_index: 2,
            ..
        }
    ));
    let _ = fs::remove_file(&bad_utf8_path);
}
