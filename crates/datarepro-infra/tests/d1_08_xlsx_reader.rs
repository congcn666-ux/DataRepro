use std::fs::{self, File};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use datarepro_core::tabular::CellRawValue;
use datarepro_infra::xlsx_reader::{read_xlsx_rows, XlsxReadError};
use rust_xlsxwriter::{Format, Workbook};
use zip::write::SimpleFileOptions;
use zip::ZipWriter;

fn temp_file(label: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "datarepro_d1_08_{}_{}.xlsx",
        label,
        std::process::id()
    ))
}

/// 验收用例 F02-T02：数字 123 配补零格式 "00000" 与文本 "00123" 可明确区分，
/// 且中间空行完整保留不丢失。
#[test]
fn f02_t02_leading_zero_formatted_number_distinguished_from_text_and_blank_rows_preserved() {
    let path = temp_file("f02_t02");
    let mut wb = Workbook::new();
    let ws = wb.add_worksheet();
    ws.set_name("Inventory").unwrap();
    ws.write_string(0, 0, "sku").unwrap();
    ws.write_string(0, 1, "qty").unwrap();

    // 物理第 2 行：数字 123 配补零格式 "00000"（显示为 00123，但底层仍是数字 123）
    let zero_pad_fmt = Format::new().set_num_format("00000");
    ws.write_number_with_format(1, 0, 123.0, &zero_pad_fmt)
        .unwrap();
    ws.write_number(1, 1, 10.0).unwrap();

    // 物理第 3 行：故意留空（中间空行必须保留，不静默丢弃）

    // 物理第 4 行：真正的文本 "00123"
    ws.write_string(3, 0, "00123").unwrap();
    ws.write_number(3, 1, 25.0).unwrap();

    wb.save(&path).unwrap();

    let out = read_xlsx_rows(&path, None).expect("read xlsx");
    assert_eq!(out.header.sheet_name.as_deref(), Some("Inventory"));
    assert_eq!(out.header.columns, vec!["sku", "qty"]);
    assert_eq!(out.rows.len(), 3, "必须保留物理第 2、3(空行)、4 行共 3 条");

    // 物理第 2 行：保留为数值 123，并标记补零格式风险，不自动变文本 "00123"
    let r1 = &out.rows[0];
    assert_eq!(r1.physical_start_row, 2);
    assert!(!r1.is_blank_row);
    assert!(matches!(
        &r1.cells[0],
        CellRawValue::Integer {
            value: 123,
            number_format: Some(fmt),
            leading_zero_format_risk: true,
        } if fmt == "00000"
    ));
    assert_eq!(out.format_risks.len(), 1);
    assert_eq!(out.format_risks[0].physical_row, 2);
    assert_eq!(out.format_risks[0].number_format, "00000");

    // 物理第 3 行：中间空行保留
    let r2 = &out.rows[1];
    assert_eq!(r2.physical_start_row, 3);
    assert!(r2.is_blank_row);
    assert_eq!(r2.cells, vec![CellRawValue::Null, CellRawValue::Null]);

    // 物理第 4 行：纯文本 "00123"
    let r3 = &out.rows[2];
    assert_eq!(r3.physical_start_row, 4);
    assert!(!r3.is_blank_row);
    assert_eq!(r3.cells[0], CellRawValue::text("00123"));

    // 核对共享字符串开销指标已采集
    assert!(out.shared_strings_count >= 3);
    assert!(out.shared_strings_xml_bytes > 0);

    let _ = fs::remove_file(&path);
}

#[test]
fn lying_dimension_xml_does_not_truncate_rows_and_cancel_releases_file_handle() {
    // 构造一个 <dimension ref="A1:B2"/> 虚报只有 2 行、但实际包含第 3 与第 4 行的合法 XLSX
    let path = temp_file("lying_dim");
    let file = File::create(&path).unwrap();
    let mut zip = ZipWriter::new(file);
    let opts = SimpleFileOptions::default();

    zip.start_file("[Content_Types].xml", opts).unwrap();
    zip.write_all(
        br#"<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>
  <Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>
</Types>"#,
    )
    .unwrap();

    zip.start_file("_rels/.rels", opts).unwrap();
    zip.write_all(
        br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>
</Relationships>"#,
    )
    .unwrap();

    zip.start_file("xl/workbook.xml", opts).unwrap();
    zip.write_all(
        br#"<?xml version="1.0" encoding="UTF-8"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets><sheet name="Sheet1" sheetId="1" r:id="rId1"/></sheets>
</workbook>"#,
    )
    .unwrap();

    zip.start_file("xl/_rels/workbook.xml.rels", opts).unwrap();
    zip.write_all(
        br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
</Relationships>"#,
    )
    .unwrap();

    // 关键：dimension 虚报 A1:B2，但实际有第 3、4 行数据
    zip.start_file("xl/worksheets/sheet1.xml", opts).unwrap();
    zip.write_all(
        br#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <dimension ref="A1:B2"/>
  <sheetData>
    <row r="1">
      <c r="A1" t="inlineStr"><is><t>sku</t></is></c>
      <c r="B1" t="inlineStr"><is><t>qty</t></is></c>
    </row>
    <row r="2">
      <c r="A2" t="inlineStr"><is><t>123</t></is></c>
      <c r="B2"><v>10</v></c>
    </row>
    <row r="3">
      <c r="A3" t="inlineStr"><is><t>00123</t></is></c>
      <c r="B3"><v>25</v></c>
    </row>
    <row r="4">
      <c r="A4" t="inlineStr"><is><t>P0004</t></is></c>
      <c r="B4"><v>99</v></c>
    </row>
  </sheetData>
</worksheet>"#,
    )
    .unwrap();
    zip.finish().unwrap();

    let out = read_xlsx_rows(&path, None).expect("must read all rows despite lying dimension");
    assert_eq!(out.rows.len(), 3, "虚报 dimension 不得截断第 3、4 行");
    assert_eq!(out.rows[1].cells[0], CellRawValue::text("00123"));
    assert_eq!(out.rows[2].cells[0], CellRawValue::text("P0004"));

    // 取消读取并验证文件句柄立即释放（Windows 下可立即重命名和重新打开）
    let cancelled = AtomicBool::new(true);
    let err = read_xlsx_rows(&path, Some(&cancelled)).expect_err("cancelled must abort");
    assert!(matches!(err, XlsxReadError::Cancelled));

    let renamed = temp_file("lying_dim_reopened");
    fs::rename(&path, &renamed).expect("file handle must be released on Windows after cancel");
    let reopened = read_xlsx_rows(&renamed, None).expect("reopen after cancel");
    assert_eq!(reopened.rows.len(), 3);

    let _ = fs::remove_file(&renamed);
}
