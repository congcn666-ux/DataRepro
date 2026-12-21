//! XLSX 单元格类型保留、补零格式风险检测与流式原行坐标读取（D1-08，覆盖 F02-T02）。
//!
//! 特性：
//! - 使用 `calamine::Xlsx::worksheet_cells_reader` 逐单元格流式读取，不依赖 `<dimension>`，防止虚报尺寸截断；
//! - 解析 `xl/styles.xml` 与单元格样式索引，精准识别数值配补零格式（如 `"00000"`），保留数值语义且标出显示差异风险，未经确认绝不改写为文本 `"00123"`；
//! - 自动保留表头与末行之间的中间空行（`is_blank_row = true`）与真实物理行号；
//! - 估算共享字符串表（`xl/sharedStrings.xml`）内存占用；
//! - 支持取消标志 `AtomicBool`，退出或取消后立即释放全部文件句柄。

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use calamine::{DataRef, Reader, Xlsx};
use datarepro_core::tabular::{CellRawValue, TabularHeaderInfo, TabularRow};
use quick_xml::events::Event;
use quick_xml::Reader as XmlReader;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use zip::ZipArchive;

use crate::xlsx_preflight::preflight_xlsx;

/// 单元格补零数字格式风险提示。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NumberFormatRisk {
    pub sheet_name: String,
    pub physical_row: u64,
    pub column_index: usize,
    pub column_name: String,
    pub raw_numeric_text: String,
    pub number_format: String,
    pub message: String,
}

/// 一次 XLSX 读取的完整结果与诊断元数据。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct XlsxReadOutput {
    pub header: TabularHeaderInfo,
    pub rows: Vec<TabularRow>,
    pub format_risks: Vec<NumberFormatRisk>,
    pub shared_strings_xml_bytes: u64,
    pub shared_strings_count: u64,
}

/// XLSX 读取错误。
#[derive(Debug, Error)]
pub enum XlsxReadError {
    #[error("XLSX 预检未通过，阻断读取（共 {0} 项阻断）")]
    PreflightBlocked(usize),
    #[error("工作表为空，缺少首行表头")]
    EmptySheet,
    #[error("表头第 {column_index} 列名称为空")]
    EmptyHeaderName { column_index: usize },
    #[error("表头存在重复列名 `{name}`（第 {column_index} 列）")]
    DuplicateHeader { name: String, column_index: usize },
    #[error("读取被用户取消")]
    Cancelled,
    #[error("calamine 错误: {0}")]
    Calamine(String),
    #[error("I/O 错误: {0}")]
    Io(#[from] std::io::Error),
}

/// 读取纯净单表 XLSX，保留单元格原始类型、原行坐标、中间空行与数字格式风险。
///
/// 在 `allow_preflight_bypass == false` 时先运行 D1-07 结构预检。
pub fn read_xlsx_rows(
    path: &Path,
    cancel_flag: Option<&AtomicBool>,
) -> Result<XlsxReadOutput, XlsxReadError> {
    check_cancelled(cancel_flag)?;

    let preflight = preflight_xlsx(path).map_err(|e| XlsxReadError::Calamine(e.to_string()))?;
    if !preflight.can_replay {
        return Err(XlsxReadError::PreflightBlocked(preflight.blockers.len()));
    }
    let sheet_name = preflight.selected_sheet.ok_or(XlsxReadError::EmptySheet)?;

    check_cancelled(cancel_flag)?;

    // 1. 解析样式表与共享字符串规模及每单元格样式索引（仅收集带格式串的单元格坐标，作用域结束即释放文件句柄）
    let (style_formats, cell_formats, ss_bytes, ss_count) =
        inspect_styles_and_shared_strings(path, &sheet_name)?;

    check_cancelled(cancel_flag)?;

    // 2. 使用 calamine 流式 cells_reader 逐单元格读取，不依赖虚报的 <dimension>
    let file = File::open(path)?;
    let mut wb =
        Xlsx::new(BufReader::new(file)).map_err(|e| XlsxReadError::Calamine(e.to_string()))?;
    let mut cells_reader = wb
        .worksheet_cells_reader(&sheet_name)
        .map_err(|e| XlsxReadError::Calamine(e.to_string()))?;

    // 按物理行号（0-based）聚合所有实际存在的单元格
    let mut row_map: BTreeMap<u32, Vec<(u32, CellRawValue)>> = BTreeMap::new();
    while let Some(cell) = cells_reader
        .next_cell()
        .map_err(|e| XlsxReadError::Calamine(e.to_string()))?
    {
        check_cancelled(cancel_flag)?;
        let (r, c) = cell.get_position();
        let fmt_code = cell_formats
            .get(&(r, c))
            .and_then(|s_idx| style_formats.get(s_idx))
            .cloned();
        let raw_val = convert_calamine_cell(cell.get_value(), fmt_code);
        row_map.entry(r).or_default().push((c, raw_val));
    }
    // 显式释放工作簿与文件句柄
    drop(cells_reader);
    drop(wb);

    if row_map.is_empty() {
        return Err(XlsxReadError::EmptySheet);
    }

    // 首行（物理第 1 行，即 r == 0，或第一条非空行）作为表头
    let (&header_r0, header_cells) = row_map.iter().next().ok_or(XlsxReadError::EmptySheet)?;
    let max_header_col = header_cells.iter().map(|(c, _)| *c).max().unwrap_or(0);
    let col_count = (max_header_col as usize) + 1;

    let mut columns = vec![String::new(); col_count];
    for (c, val) in header_cells {
        if let Some(txt) = val.display_text() {
            columns[*c as usize] = txt;
        }
    }

    let mut seen_cols = BTreeSet::new();
    for (idx, col) in columns.iter().enumerate() {
        if col.trim().is_empty() {
            return Err(XlsxReadError::EmptyHeaderName {
                column_index: idx + 1,
            });
        }
        if !seen_cols.insert(col.clone()) {
            return Err(XlsxReadError::DuplicateHeader {
                name: col.clone(),
                column_index: idx + 1,
            });
        }
    }

    let header = TabularHeaderInfo {
        sheet_name: Some(sheet_name.clone()),
        columns: columns.clone(),
        has_utf8_bom: false,
        header_physical_start_row: u64::from(header_r0) + 1,
        header_physical_end_row: u64::from(header_r0) + 1,
    };

    let mut rows = Vec::new();
    let mut format_risks = Vec::new();
    let last_r0 = *row_map.keys().next_back().unwrap_or(&header_r0);

    for (idx, r0) in ((header_r0 + 1)..=last_r0).enumerate() {
        check_cancelled(cancel_flag)?;
        let logical_row = (idx as u64) + 1;
        let physical_row = u64::from(r0) + 1;
        let mut cells = vec![CellRawValue::Null; col_count];
        let mut is_blank = true;

        if let Some(row_entries) = row_map.get(&r0) {
            for (c0, val) in row_entries {
                let c_idx = *c0 as usize;
                if c_idx < col_count {
                    if !val.is_empty_or_null() {
                        is_blank = false;
                    }
                    // 收集补零数字格式风险（例如数值 123 配格式 "00000"）
                    match val {
                        CellRawValue::Integer {
                            value,
                            number_format: Some(ref fmt),
                            leading_zero_format_risk: true,
                        } => {
                            format_risks.push(NumberFormatRisk {
                                sheet_name: sheet_name.clone(),
                                physical_row,
                                column_index: c_idx + 1,
                                column_name: columns[c_idx].clone(),
                                raw_numeric_text: value.to_string(),
                                number_format: fmt.clone(),
                                message: format!(
                                    "数值 {value} 使用补零格式 `{fmt}`，保留为数值类型，未经确认不按补零文本重放"
                                ),
                            });
                        }
                        CellRawValue::Number {
                            value_text,
                            number_format: Some(ref fmt),
                            leading_zero_format_risk: true,
                        } => {
                            format_risks.push(NumberFormatRisk {
                                sheet_name: sheet_name.clone(),
                                physical_row,
                                column_index: c_idx + 1,
                                column_name: columns[c_idx].clone(),
                                raw_numeric_text: value_text.clone(),
                                number_format: fmt.clone(),
                                message: format!(
                                    "数值 {value_text} 使用补零格式 `{fmt}`，保留为数值类型，未经确认不按补零文本重放"
                                ),
                            });
                        }
                        _ => {}
                    }
                    cells[c_idx] = val.clone();
                }
            }
        }

        rows.push(TabularRow {
            logical_row,
            physical_start_row: physical_row,
            physical_end_row: physical_row,
            is_blank_row: is_blank,
            cells,
        });
    }

    Ok(XlsxReadOutput {
        header,
        rows,
        format_risks,
        shared_strings_xml_bytes: ss_bytes,
        shared_strings_count: ss_count,
    })
}

fn check_cancelled(flag: Option<&AtomicBool>) -> Result<(), XlsxReadError> {
    if flag.is_some_and(|f| f.load(Ordering::Relaxed)) {
        return Err(XlsxReadError::Cancelled);
    }
    Ok(())
}

fn convert_calamine_cell(val: &DataRef<'_>, number_format: Option<String>) -> CellRawValue {
    let leading_zero_risk = number_format
        .as_deref()
        .is_some_and(is_leading_zero_number_format);

    match val {
        DataRef::Empty => CellRawValue::Null,
        DataRef::String(s) => CellRawValue::Text {
            value: s.to_string(),
        },
        DataRef::SharedString(s) => CellRawValue::Text {
            value: (*s).to_string(),
        },
        DataRef::Int(i) => CellRawValue::Integer {
            value: *i,
            number_format,
            leading_zero_format_risk: leading_zero_risk,
        },
        DataRef::Float(f) => {
            if f.fract() == 0.0 && *f >= (i64::MIN as f64) && *f <= (i64::MAX as f64) {
                CellRawValue::Integer {
                    value: *f as i64,
                    number_format,
                    leading_zero_format_risk: leading_zero_risk,
                }
            } else {
                CellRawValue::Number {
                    value_text: f.to_string(),
                    number_format,
                    leading_zero_format_risk: leading_zero_risk,
                }
            }
        }
        DataRef::Bool(b) => CellRawValue::Boolean { value: *b },
        DataRef::DateTime(dt) => CellRawValue::DateTimeSerial {
            serial: dt.as_f64(),
            number_format,
        },
        DataRef::DateTimeIso(s) | DataRef::DurationIso(s) => CellRawValue::Text {
            value: s.to_string(),
        },
        DataRef::Error(err) => CellRawValue::Text {
            value: format!("#ERR:{err:?}"),
        },
    }
}

/// 判断 Excel 数字格式码是否为补零格式（如 `"00000"`、`"000000"`，排除小数和日期格式）。
pub fn is_leading_zero_number_format(fmt: &str) -> bool {
    let primary = fmt.split(';').next().unwrap_or(fmt).trim();
    if primary.is_empty() {
        return false;
    }
    let lower = primary.to_ascii_lowercase();
    if lower.contains('y') || lower.contains('m') || lower.contains('d') || lower.contains('h') {
        return false;
    }
    let int_part = primary.split('.').next().unwrap_or(primary);
    let zero_count = int_part.bytes().filter(|&b| b == b'0').count();
    zero_count >= 2
}

type StyleInspection = (BTreeMap<u32, String>, BTreeMap<(u32, u32), u32>, u64, u64);

/// 只读扫描 `xl/styles.xml`、`xl/sharedStrings.xml` 与目标工作表的单元格样式索引 `s="..."`。
fn inspect_styles_and_shared_strings(
    path: &Path,
    sheet_name: &str,
) -> Result<StyleInspection, XlsxReadError> {
    let file = File::open(path)?;
    let mut archive = ZipArchive::new(BufReader::new(file))
        .map_err(|e| XlsxReadError::Calamine(e.to_string()))?;

    // 1. 解析 styles.xml 中的 cellXfs -> formatCode
    let style_formats = if let Ok(mut entry) = archive.by_name("xl/styles.xml") {
        let mut xml = String::new();
        entry.read_to_string(&mut xml)?;
        parse_styles_number_formats(&xml)
    } else {
        BTreeMap::new()
    };

    // 2. 测量 sharedStrings.xml 大小与条数
    let (ss_bytes, ss_count) = if let Ok(mut entry) = archive.by_name("xl/sharedStrings.xml") {
        let size = entry.size();
        let mut xml = String::new();
        entry.read_to_string(&mut xml)?;
        let count = count_shared_strings(&xml);
        (size, count)
    } else {
        (0, 0)
    };

    // 3. 定位目标工作表路径，仅收集引用了非空格式串样式的单元格 (r0, c0) -> style_idx
    let mut cell_formats = BTreeMap::new();
    if !style_formats.is_empty() {
        if let Some(sheet_xml_path) = resolve_sheet_xml_path(&mut archive, sheet_name) {
            if let Ok(mut entry) = archive.by_name(&sheet_xml_path) {
                let mut xml = String::new();
                entry.read_to_string(&mut xml)?;
                scan_cell_style_indices(&xml, &style_formats, &mut cell_formats);
            }
        }
    }

    Ok((style_formats, cell_formats, ss_bytes, ss_count))
}

fn parse_styles_number_formats(xml: &str) -> BTreeMap<u32, String> {
    let mut custom_fmts: BTreeMap<u32, String> = BTreeMap::new();
    let mut xf_formats: BTreeMap<u32, String> = BTreeMap::new();
    let mut reader = XmlReader::from_str(xml);
    let mut in_cell_xfs = false;
    let mut xf_idx = 0u32;

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let qn = e.name();
                let local = local_name(qn.as_ref());
                if local == b"cellXfs" {
                    in_cell_xfs = true;
                } else if local == b"numFmt" {
                    record_num_fmt(&e, &mut custom_fmts);
                } else if in_cell_xfs && local == b"xf" {
                    record_xf(&e, xf_idx, &custom_fmts, &mut xf_formats);
                    xf_idx += 1;
                }
            }
            Ok(Event::Empty(e)) => {
                let qn = e.name();
                let local = local_name(qn.as_ref());
                if local == b"numFmt" {
                    record_num_fmt(&e, &mut custom_fmts);
                } else if in_cell_xfs && local == b"xf" {
                    record_xf(&e, xf_idx, &custom_fmts, &mut xf_formats);
                    xf_idx += 1;
                }
            }
            Ok(Event::End(e)) => {
                let qn = e.name();
                if local_name(qn.as_ref()) == b"cellXfs" {
                    in_cell_xfs = false;
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }

    xf_formats
}

fn record_num_fmt(e: &quick_xml::events::BytesStart<'_>, out: &mut BTreeMap<u32, String>) {
    let mut id: Option<u32> = None;
    let mut code: Option<String> = None;
    for attr in e.attributes().flatten() {
        let k = local_name(attr.key.as_ref());
        let v = attr.unescape_value().unwrap_or_default();
        if k == b"numFmtId" {
            id = v.parse::<u32>().ok();
        } else if k == b"formatCode" {
            code = Some(v.into_owned());
        }
    }
    if let (Some(i), Some(c)) = (id, code) {
        out.insert(i, c);
    }
}

fn record_xf(
    e: &quick_xml::events::BytesStart<'_>,
    xf_idx: u32,
    custom_fmts: &BTreeMap<u32, String>,
    out: &mut BTreeMap<u32, String>,
) {
    for attr in e.attributes().flatten() {
        if local_name(attr.key.as_ref()) == b"numFmtId" {
            if let Ok(fid) = attr.unescape_value().unwrap_or_default().parse::<u32>() {
                if let Some(code) = custom_fmts.get(&fid) {
                    out.insert(xf_idx, code.clone());
                } else if let Some(builtin) = builtin_date_or_special_fmt(fid) {
                    out.insert(xf_idx, builtin.to_string());
                }
            }
        }
    }
}

fn builtin_date_or_special_fmt(id: u32) -> Option<&'static str> {
    match id {
        14 => Some("mm-dd-yy"),
        15 => Some("d-mmm-yy"),
        16 => Some("d-mmm"),
        17 => Some("mmm-yy"),
        22 => Some("m/d/yy h:mm"),
        _ => None,
    }
}

fn count_shared_strings(xml: &str) -> u64 {
    let mut reader = XmlReader::from_str(xml);
    let mut count = 0u64;
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) => {
                let qn = e.name();
                if local_name(qn.as_ref()) == b"si" {
                    count += 1;
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    count
}

fn resolve_sheet_xml_path(
    archive: &mut ZipArchive<BufReader<File>>,
    target_sheet_name: &str,
) -> Option<String> {
    let mut wb_xml = String::new();
    archive
        .by_name("xl/workbook.xml")
        .ok()?
        .read_to_string(&mut wb_xml)
        .ok()?;
    let mut rel_id = None;
    let mut reader = XmlReader::from_str(&wb_xml);
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) => {
                let qn = e.name();
                if local_name(qn.as_ref()) == b"sheet" {
                    let mut name = String::new();
                    let mut rid = String::new();
                    for attr in e.attributes().flatten() {
                        let k = local_name(attr.key.as_ref());
                        let v = attr.unescape_value().unwrap_or_default().into_owned();
                        if k == b"name" {
                            name = v;
                        } else if k == b"id" {
                            rid = v;
                        }
                    }
                    if name == target_sheet_name {
                        rel_id = Some(rid);
                        break;
                    }
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    let rid = rel_id?;

    let mut rels_xml = String::new();
    archive
        .by_name("xl/_rels/workbook.xml.rels")
        .ok()?
        .read_to_string(&mut rels_xml)
        .ok()?;
    let mut r_reader = XmlReader::from_str(&rels_xml);
    loop {
        match r_reader.read_event() {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) => {
                let qn = e.name();
                if local_name(qn.as_ref()) == b"Relationship" {
                    let mut id = String::new();
                    let mut target = String::new();
                    for attr in e.attributes().flatten() {
                        let k = local_name(attr.key.as_ref());
                        let v = attr.unescape_value().unwrap_or_default().into_owned();
                        if k == b"Id" {
                            id = v;
                        } else if k == b"Target" {
                            target = v;
                        }
                    }
                    if id == rid {
                        let trimmed = target.trim_start_matches('/');
                        return Some(if trimmed.starts_with("xl/") {
                            trimmed.to_string()
                        } else {
                            format!("xl/{trimmed}")
                        });
                    }
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    None
}

fn scan_cell_style_indices(
    xml: &str,
    style_formats: &BTreeMap<u32, String>,
    out: &mut BTreeMap<(u32, u32), u32>,
) {
    let mut reader = XmlReader::from_str(xml);
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) => {
                let qn = e.name();
                if local_name(qn.as_ref()) == b"c" {
                    let mut cell_ref = String::new();
                    let mut style_idx: Option<u32> = None;
                    for attr in e.attributes().flatten() {
                        let k = local_name(attr.key.as_ref());
                        let v = attr.unescape_value().unwrap_or_default();
                        if k == b"r" {
                            cell_ref = v.into_owned();
                        } else if k == b"s" {
                            style_idx = v.parse::<u32>().ok();
                        }
                    }
                    if let Some(s) = style_idx {
                        if style_formats.contains_key(&s) {
                            if let Some((r0, c0)) = parse_a1_ref(&cell_ref) {
                                out.insert((r0, c0), s);
                            }
                        }
                    }
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
}

/// 将 A1 坐标（如 `"C12"`）转为 0-based `(row, col)`。
fn parse_a1_ref(a1: &str) -> Option<(u32, u32)> {
    let mut col: u32 = 0;
    let mut row_start = 0usize;
    for (idx, b) in a1.bytes().enumerate() {
        if b.is_ascii_alphabetic() {
            let upper = b.to_ascii_uppercase();
            col = col
                .checked_mul(26)?
                .checked_add(u32::from(upper - b'A') + 1)?;
            row_start = idx + 1;
        } else {
            break;
        }
    }
    if col == 0 {
        return None;
    }
    let row_1based: u32 = a1[row_start..].parse().ok()?;
    if row_1based == 0 {
        return None;
    }
    Some((row_1based - 1, col - 1))
}

fn local_name(raw: &[u8]) -> &[u8] {
    match raw.iter().rposition(|&b| b == b':') {
        Some(pos) => &raw[pos + 1..],
        None => raw,
    }
}
