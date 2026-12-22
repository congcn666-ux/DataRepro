use std::fs;
use std::path::PathBuf;

use datarepro_core::tabular::{CellRawValue, CsvReadOptions};
use datarepro_infra::candidate_rebuild::{
    rebuild_csv_candidate, rebuild_xlsx_candidate, CandidateRebuildError,
};
use datarepro_infra::csv_reader::CsvStreamReader;
use datarepro_infra::hash::sha256_file_prefixed;
use datarepro_infra::xlsx_reader::read_xlsx_rows;
use rust_xlsxwriter::Workbook;

fn temp_dir(label: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("datarepro_d4_03_{}_{}", label, std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn csv_candidate_keeps_text_sku_order_and_does_not_touch_original() {
    let dir = temp_dir("csv");
    let original = dir.join("original.csv");
    fs::write(
        &original,
        "sku,note\n00123,plain\n123,=1+1\nP0001,\n\nP0002,tail\n",
    )
    .unwrap();
    {
        let mut original_reader =
            CsvStreamReader::open_path(&original, CsvReadOptions::default()).unwrap();
        let mut logical = Vec::new();
        let mut blanks = Vec::new();
        while let Some(row) = original_reader.next_row().unwrap() {
            logical.push((row.logical_row, row.physical_start_row, row.is_blank_row));
            if row.is_blank_row {
                blanks.push(row.physical_start_row);
            }
        }
        assert_eq!(
            logical,
            vec![
                (1, 2, false),
                (2, 3, false),
                (3, 4, false),
                (4, 5, true),
                (5, 6, false)
            ]
        );
        assert_eq!(blanks, vec![5]);
    }
    let before = sha256_file_prefixed(&original).unwrap();
    let output = dir.join("candidate.csv");
    let result = rebuild_csv_candidate(
        &original,
        &output,
        &[1, 2, 4, 5],
        &CsvReadOptions::default(),
    )
    .unwrap();
    assert_eq!(result.row_count, 4);
    assert_eq!(result.mapping[0].origin_logical_row, 1);
    assert_eq!(result.mapping[2].origin_logical_row, 4);
    assert_eq!(result.mapping[2].origin_physical_start_row, 5);
    assert_eq!(result.mapping[3].origin_physical_start_row, 6);
    assert_eq!(sha256_file_prefixed(&original).unwrap(), before);

    let mut reader = CsvStreamReader::open_path(&output, CsvReadOptions::default()).unwrap();
    assert_eq!(reader.header().columns, vec!["sku", "note"]);
    let r1 = reader.next_row().unwrap().unwrap();
    let r2 = reader.next_row().unwrap().unwrap();
    let r3 = reader.next_row().unwrap().unwrap();
    let r4 = reader.next_row().unwrap().unwrap();
    assert!(reader.next_row().unwrap().is_none());
    assert_eq!(r1.cells[0], CellRawValue::text("00123"));
    assert_eq!(r2.cells[0], CellRawValue::text("123"));
    assert_eq!(r2.cells[1], CellRawValue::text("=1+1"));
    assert!(r3.is_blank_row);
    assert_eq!(r4.cells[0], CellRawValue::text("P0002"));
    assert_eq!(
        [
            r1.logical_row,
            r2.logical_row,
            r3.logical_row,
            r4.logical_row
        ],
        [1, 2, 3, 4]
    );

    let overwrite =
        rebuild_csv_candidate(&original, &original, &[1], &CsvReadOptions::default()).unwrap_err();
    assert!(matches!(
        overwrite,
        CandidateRebuildError::WouldOverwriteOriginal(_)
    ));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn csv_header_only_candidate_is_valid_empty_table() {
    let dir = temp_dir("empty");
    let original = dir.join("original.csv");
    fs::write(&original, "sku,note\n00123,plain\n").unwrap();
    let output = dir.join("header_only.csv");
    let result =
        rebuild_csv_candidate(&original, &output, &[], &CsvReadOptions::default()).unwrap();
    assert_eq!(result.row_count, 0);
    let mut reader = CsvStreamReader::open_path(&output, CsvReadOptions::default()).unwrap();
    assert_eq!(reader.header().columns, vec!["sku", "note"]);
    assert!(reader.next_row().unwrap().is_none());
    let _ = fs::remove_dir_all(&dir);
}

fn write_sample_xlsx(path: &std::path::Path) {
    let mut wb = Workbook::new();
    let ws = wb.add_worksheet();
    ws.set_name("Inventory").unwrap();
    ws.write_string(0, 0, "sku").unwrap();
    ws.write_string(0, 1, "note").unwrap();
    ws.write_string(0, 2, "qty").unwrap();
    ws.write_string(1, 0, "00123").unwrap();
    ws.write_string(1, 1, "plain").unwrap();
    ws.write_number(1, 2, 2.0).unwrap();
    ws.write_string(2, 0, "123").unwrap();
    ws.write_string(2, 1, "=1+1").unwrap();
    ws.write_number(2, 2, 3.0).unwrap();
    // 物理第 4 行留空
    ws.write_string(4, 0, "P0002").unwrap();
    ws.write_string(4, 1, "tail").unwrap();
    ws.write_number(4, 2, 4.0).unwrap();
    wb.save(path).unwrap();
}

#[test]
fn xlsx_candidate_keeps_text_types_blank_rows_and_sheet_name() {
    let dir = temp_dir("xlsx");
    let original = dir.join("original.xlsx");
    write_sample_xlsx(&original);
    let before = sha256_file_prefixed(&original).unwrap();
    let source = read_xlsx_rows(&original, None).unwrap();
    assert_eq!(source.header.sheet_name.as_deref(), Some("Inventory"));
    assert_eq!(source.rows.len(), 4);
    assert!(source.rows[2].is_blank_row);
    assert_eq!(source.rows[0].cells[0], CellRawValue::text("00123"));
    assert_eq!(source.rows[1].cells[1], CellRawValue::text("=1+1"));

    let output = dir.join("candidate.xlsx");
    let result = rebuild_xlsx_candidate(&original, &output, &[1, 2, 3, 4]).unwrap();
    assert_eq!(result.row_count, 4);
    assert_eq!(sha256_file_prefixed(&original).unwrap(), before);

    let reread = read_xlsx_rows(&output, None).unwrap();
    assert_eq!(reread.header.sheet_name.as_deref(), Some("Inventory"));
    assert_eq!(reread.header.columns, vec!["sku", "note", "qty"]);
    assert_eq!(reread.rows.len(), 4);
    assert_eq!(reread.rows[0].cells[0], CellRawValue::text("00123"));
    assert_eq!(reread.rows[1].cells[0], CellRawValue::text("123"));
    assert_eq!(reread.rows[1].cells[1], CellRawValue::text("=1+1"));
    assert!(reread.rows[2].is_blank_row);
    assert_eq!(reread.rows[3].cells[0], CellRawValue::text("P0002"));
    assert!(matches!(
        reread.rows[0].cells[2],
        CellRawValue::Integer { value: 2, .. }
    ));

    let subset = dir.join("subset.xlsx");
    let subset_result = rebuild_xlsx_candidate(&original, &subset, &[1, 3, 4]).unwrap();
    assert_eq!(subset_result.mapping[1].origin_logical_row, 3);
    let subset_read = read_xlsx_rows(&subset, None).unwrap();
    assert_eq!(subset_read.rows.len(), 3);
    assert_eq!(subset_read.rows[0].cells[0], CellRawValue::text("00123"));
    assert!(subset_read.rows[1].is_blank_row);
    assert_eq!(subset_read.rows[2].cells[0], CellRawValue::text("P0002"));

    let empty = dir.join("header_only.xlsx");
    let empty_result = rebuild_xlsx_candidate(&original, &empty, &[]).unwrap();
    assert_eq!(empty_result.row_count, 0);
    let empty_read = read_xlsx_rows(&empty, None).unwrap();
    assert_eq!(empty_read.header.sheet_name.as_deref(), Some("Inventory"));
    assert!(empty_read.rows.is_empty());

    let overwrite = rebuild_xlsx_candidate(&original, &original, &[1]).unwrap_err();
    assert!(matches!(
        overwrite,
        CandidateRebuildError::WouldOverwriteOriginal(_)
    ));
    let _ = fs::remove_dir_all(&dir);
}
