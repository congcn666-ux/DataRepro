use std::fs::{self, File};
use std::io::Write;
use std::path::PathBuf;

use datarepro_infra::hash::sha256_file_prefixed;
use datarepro_infra::xlsx_preflight::{preflight_xlsx, XlsxBlockerKind};
use rust_xlsxwriter::{Format, Workbook};
use zip::write::SimpleFileOptions;
use zip::ZipWriter;

fn temp_file(label: &str, ext: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "datarepro_d1_07_{}_{}.{}",
        label,
        std::process::id(),
        ext
    ))
}

#[test]
fn clean_single_sheet_pure_value_xlsx_passes_preflight() {
    let path = temp_file("clean", "xlsx");
    let mut wb = Workbook::new();
    let ws = wb.add_worksheet();
    ws.set_name("Products").unwrap();
    ws.write_string(0, 0, "sku").unwrap();
    ws.write_string(0, 1, "qty").unwrap();
    ws.write_string(1, 0, "00123").unwrap();
    ws.write_number(1, 1, 25.0).unwrap();
    wb.save(&path).unwrap();

    let digest_before = sha256_file_prefixed(&path).unwrap();
    let report = preflight_xlsx(&path).expect("preflight clean xlsx");
    assert!(
        report.can_replay,
        "unexpected blockers: {:?}",
        report.blockers
    );
    assert_eq!(report.selected_sheet.as_deref(), Some("Products"));
    assert_eq!(report.visible_sheets, vec!["Products"]);
    assert!(report.hidden_sheets.is_empty());
    assert_eq!(report.source_digest, digest_before);
    assert_eq!(sha256_file_prefixed(&path).unwrap(), digest_before);

    let _ = fs::remove_file(&path);
}

/// 验收用例 F02-T03：含公式或外链的 XLSX → 列出阻断项及精确位置，源文件摘要不变，且改扩展名不能绕过。
#[test]
fn f02_t03_formula_merged_multi_sheet_and_renamed_xlsx_are_blocked_with_locations() {
    // 1. 含公式与合并单元格，并伪装成 .csv 扩展名
    let formula_path = temp_file("formula_renamed", "csv");
    let mut wb = Workbook::new();
    let ws = wb.add_worksheet();
    ws.set_name("Orders").unwrap();
    ws.write_string(0, 0, "qty").unwrap();
    ws.write_string(0, 1, "price").unwrap();
    ws.write_string(0, 2, "amount").unwrap();
    ws.write_number(1, 0, 10.0).unwrap();
    ws.write_number(1, 1, 12.5).unwrap();
    ws.write_formula(1, 2, "=A2*B2").unwrap();
    ws.merge_range(2, 0, 2, 1, "MergedNote", &Format::new())
        .unwrap();
    wb.save(&formula_path).unwrap();

    let digest_before = sha256_file_prefixed(&formula_path).unwrap();
    let report = preflight_xlsx(&formula_path).expect("preflight renamed xlsx");
    assert!(!report.can_replay);
    assert!(
        report
            .blockers
            .iter()
            .any(|b| b.kind == XlsxBlockerKind::Formula && b.location == "Orders!C2"),
        "expected formula at Orders!C2, got {:?}",
        report.blockers
    );
    assert!(
        report
            .blockers
            .iter()
            .any(|b| b.kind == XlsxBlockerKind::MergedCells && b.location == "Orders!A3:B3"),
        "expected merged cells at Orders!A3:B3, got {:?}",
        report.blockers
    );
    assert_eq!(report.source_digest, digest_before);
    assert_eq!(sha256_file_prefixed(&formula_path).unwrap(), digest_before);
    let _ = fs::remove_file(&formula_path);

    // 2. 多工作表 + 隐藏工作表 + 隐藏行
    let multi_path = temp_file("multi_hidden", "xlsx");
    let mut wb2 = Workbook::new();
    let ws1 = wb2.add_worksheet();
    ws1.set_name("SheetA").unwrap();
    ws1.write_string(0, 0, "sku").unwrap();
    ws1.write_string(1, 0, "123").unwrap();
    ws1.set_row_hidden(1).unwrap();
    let ws2 = wb2.add_worksheet();
    ws2.set_name("SheetB").unwrap();
    ws2.write_string(0, 0, "sku").unwrap();
    let ws3 = wb2.add_worksheet();
    ws3.set_name("SecretHidden").unwrap();
    ws3.set_hidden(true);
    wb2.save(&multi_path).unwrap();

    let report2 = preflight_xlsx(&multi_path).expect("preflight multi/hidden");
    assert!(!report2.can_replay);
    assert!(report2
        .blockers
        .iter()
        .any(|b| b.kind == XlsxBlockerKind::MultipleVisibleSheets));
    assert!(report2
        .blockers
        .iter()
        .any(|b| b.kind == XlsxBlockerKind::HiddenSheet && b.location.contains("SecretHidden")));
    assert!(report2
        .blockers
        .iter()
        .any(|b| b.kind == XlsxBlockerKind::HiddenRowsOrCols && b.location == "SheetA!row:2"));
    let _ = fs::remove_file(&multi_path);
}

#[test]
fn f02_t03_external_link_and_macro_container_parts_are_blocked() {
    let path = temp_file("extlink_macro", "xlsx");
    let file = File::create(&path).unwrap();
    let mut zip = ZipWriter::new(file);
    let opts = SimpleFileOptions::default();

    zip.start_file("[Content_Types].xml", opts).unwrap();
    zip.write_all(br#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"/>"#).unwrap();

    zip.start_file("xl/workbook.xml", opts).unwrap();
    zip.write_all(
        br#"<?xml version="1.0" encoding="UTF-8"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets><sheet name="Sheet1" sheetId="1" r:id="rId1"/></sheets>
  <externalReferences><externalReference r:id="rId2"/></externalReferences>
</workbook>"#,
    )
    .unwrap();

    zip.start_file("xl/_rels/workbook.xml.rels", opts).unwrap();
    zip.write_all(
        br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/externalLink" Target="https://example.invalid/other.xlsx" TargetMode="External"/>
</Relationships>"#,
    )
    .unwrap();

    zip.start_file("xl/worksheets/sheet1.xml", opts).unwrap();
    zip.write_all(br#"<?xml version="1.0" encoding="UTF-8"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData/></worksheet>"#).unwrap();

    zip.start_file("xl/vbaProject.bin", opts).unwrap();
    zip.write_all(b"FAKE_VBA_BINARY").unwrap();

    zip.finish().unwrap();

    let digest_before = sha256_file_prefixed(&path).unwrap();
    let report = preflight_xlsx(&path).expect("preflight extlink+macro");
    assert!(!report.can_replay);
    assert!(report
        .blockers
        .iter()
        .any(|b| b.kind == XlsxBlockerKind::ExternalLink));
    assert!(report
        .blockers
        .iter()
        .any(|b| b.kind == XlsxBlockerKind::Macro && b.location == "xl/vbaProject.bin"));
    assert_eq!(sha256_file_prefixed(&path).unwrap(), digest_before);

    let _ = fs::remove_file(&path);
}
