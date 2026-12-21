//! XLSX 容器结构与不支持对象预检（D1-07，覆盖 F02-T03）。
//!
//! 遵循 ADR-02：
//! - 绝不依赖文件扩展名判断格式，基于 ZIP / OOXML 容器内容及 `calamine` 核验；
//! - 受限 ZIP 扫描限制条目数与单部件解压上限，防范异常压缩包；
//! - 精确列出公式、宏、合并单元格、外链、多工作表、隐藏工作表、隐藏行列、透视表等阻断对象与位置；
//! - 全程只读打开原件，不修改源文件任何字节。

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

use calamine::{Reader, Xlsx};
use quick_xml::events::Event;
use quick_xml::Reader as XmlReader;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use zip::ZipArchive;

use crate::hash::sha256_file_prefixed;

/// 受限 ZIP 预检安全上限。
const MAX_ZIP_ENTRIES: usize = 2_048;
const MAX_XML_ENTRY_BYTES: u64 = 64 * 1024 * 1024; // 64 MiB

/// 阻断重放的不支持对象类别。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum XlsxBlockerKind {
    InvalidContainer,
    NotSpreadsheetMl,
    NoVisibleSheet,
    MultipleVisibleSheets,
    HiddenSheet,
    Formula,
    Macro,
    MergedCells,
    ExternalLink,
    HiddenRowsOrCols,
    PivotOrConnection,
}

/// 单个阻断项（精确包含类别、部件或单元格坐标、说明）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct XlsxBlocker {
    pub kind: XlsxBlockerKind,
    pub location: String,
    pub detail: String,
}

/// XLSX 预检报告。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct XlsxPreflightReport {
    pub source_digest: String,
    pub can_replay: bool,
    pub visible_sheets: Vec<String>,
    pub hidden_sheets: Vec<String>,
    pub selected_sheet: Option<String>,
    pub blockers: Vec<XlsxBlocker>,
}

/// 预检 I/O 错误。
#[derive(Debug, Error)]
pub enum XlsxPreflightError {
    #[error("读取源文件失败: {0}")]
    Io(#[from] std::io::Error),
    #[error("计算文件摘要失败: {0}")]
    Hash(String),
}

#[derive(Debug, Clone)]
struct SheetMeta {
    name: String,
    state: String,
    rel_id: String,
}

/// 对任意路径执行只读 XLSX 结构预检（忽略扩展名，按容器真实内容识别）。
pub fn preflight_xlsx(path: &Path) -> Result<XlsxPreflightReport, XlsxPreflightError> {
    let source_digest = sha256_file_prefixed(path).map_err(XlsxPreflightError::Hash)?;
    let mut blockers = Vec::new();
    let mut visible_sheets = Vec::new();
    let mut hidden_sheets = Vec::new();

    // 1. 受限 ZIP 打开与条目遍历
    let file = File::open(path)?;
    let mut archive = match ZipArchive::new(BufReader::new(file)) {
        Ok(a) => a,
        Err(err) => {
            blockers.push(XlsxBlocker {
                kind: XlsxBlockerKind::InvalidContainer,
                location: "container".to_string(),
                detail: format!("文件不是合法的 ZIP/OOXML 容器: {err}"),
            });
            return Ok(XlsxPreflightReport {
                source_digest,
                can_replay: false,
                visible_sheets,
                hidden_sheets,
                selected_sheet: None,
                blockers,
            });
        }
    };

    if archive.len() > MAX_ZIP_ENTRIES {
        blockers.push(XlsxBlocker {
            kind: XlsxBlockerKind::InvalidContainer,
            location: "container".to_string(),
            detail: format!(
                "ZIP 条目数 {} 超过安全上限 {}",
                archive.len(),
                MAX_ZIP_ENTRIES
            ),
        });
        return Ok(XlsxPreflightReport {
            source_digest,
            can_replay: false,
            visible_sheets,
            hidden_sheets,
            selected_sheet: None,
            blockers,
        });
    }

    let mut has_content_types = false;
    let mut has_workbook_xml = false;
    let mut entry_names = Vec::with_capacity(archive.len());

    for idx in 0..archive.len() {
        let entry = match archive.by_index(idx) {
            Ok(e) => e,
            Err(err) => {
                blockers.push(XlsxBlocker {
                    kind: XlsxBlockerKind::InvalidContainer,
                    location: format!("entry[{idx}]"),
                    detail: format!("无法读取压缩包条目: {err}"),
                });
                continue;
            }
        };
        let name = entry.name().to_string();
        let lower = name.to_ascii_lowercase();
        if lower == "[content_types].xml" {
            has_content_types = true;
        }
        if lower == "xl/workbook.xml" {
            has_workbook_xml = true;
        }

        // 宏项目检测
        if lower.contains("vbaproject.bin") || lower.ends_with(".bin") && lower.contains("macro") {
            blockers.push(XlsxBlocker {
                kind: XlsxBlockerKind::Macro,
                location: name.clone(),
                detail: "检测到 VBA 宏部件，首版不支持含宏工作簿重放".to_string(),
            });
        }
        // 外部链接部件检测
        if lower.starts_with("xl/externallinks/") {
            blockers.push(XlsxBlocker {
                kind: XlsxBlockerKind::ExternalLink,
                location: name.clone(),
                detail: "检测到工作簿外部链接部件，首版阻断重放".to_string(),
            });
        }
        // 透视表与外部数据连接检测
        if lower.starts_with("xl/pivottables/")
            || lower.starts_with("xl/pivotcache/")
            || lower == "xl/connections.xml"
            || lower.starts_with("xl/querytables/")
        {
            blockers.push(XlsxBlocker {
                kind: XlsxBlockerKind::PivotOrConnection,
                location: name.clone(),
                detail: "检测到透视表或外部数据连接对象，首版阻断重放".to_string(),
            });
        }

        entry_names.push(name);
    }

    if !has_content_types || !has_workbook_xml {
        blockers.push(XlsxBlocker {
            kind: XlsxBlockerKind::NotSpreadsheetMl,
            location: "container".to_string(),
            detail: "ZIP 容器缺少 [Content_Types].xml 或 xl/workbook.xml，不是有效的 XLSX 工作簿"
                .to_string(),
        });
        return Ok(XlsxPreflightReport {
            source_digest,
            can_replay: false,
            visible_sheets,
            hidden_sheets,
            selected_sheet: None,
            blockers,
        });
    }

    // 2. 扫描所有 .rels 文件中的外部关系（TargetMode="External"）
    for name in &entry_names {
        if name.to_ascii_lowercase().ends_with(".rels") {
            if let Ok(xml) = read_zip_entry_limited(&mut archive, name) {
                scan_rels_for_external(&xml, name, &mut blockers);
            }
        }
    }

    // 3. 解析 xl/workbook.xml 与 xl/_rels/workbook.xml.rels
    let workbook_xml = read_zip_entry_limited(&mut archive, "xl/workbook.xml").unwrap_or_default();
    let (sheets, has_ext_refs) = parse_workbook_xml(&workbook_xml);
    if has_ext_refs {
        blockers.push(XlsxBlocker {
            kind: XlsxBlockerKind::ExternalLink,
            location: "xl/workbook.xml".to_string(),
            detail: "workbook.xml 声明了 externalReferences 外部引用".to_string(),
        });
    }

    let rel_map = read_zip_entry_limited(&mut archive, "xl/_rels/workbook.xml.rels")
        .map(|xml| parse_rels_targets(&xml))
        .unwrap_or_default();

    for sheet in &sheets {
        if sheet.state == "visible" || sheet.state.is_empty() {
            visible_sheets.push(sheet.name.clone());
        } else {
            hidden_sheets.push(sheet.name.clone());
            blockers.push(XlsxBlocker {
                kind: XlsxBlockerKind::HiddenSheet,
                location: format!("sheet:{}", sheet.name),
                detail: format!(
                    "工作表 `{}` 为隐藏状态（state={}）",
                    sheet.name, sheet.state
                ),
            });
        }
    }

    if visible_sheets.is_empty() {
        blockers.push(XlsxBlocker {
            kind: XlsxBlockerKind::NoVisibleSheet,
            location: "xl/workbook.xml".to_string(),
            detail: "工作簿不包含任何可见工作表".to_string(),
        });
    } else if visible_sheets.len() > 1 {
        blockers.push(XlsxBlocker {
            kind: XlsxBlockerKind::MultipleVisibleSheets,
            location: "xl/workbook.xml".to_string(),
            detail: format!(
                "工作簿包含 {} 张可见工作表（{}），首版仅支持单张可见工作表",
                visible_sheets.len(),
                visible_sheets.join(", ")
            ),
        });
    }

    // 4. 对每张工作表 XML 做流式对象检查（公式、合并单元格、隐藏行列）
    for sheet in &sheets {
        if let Some(target) = rel_map.get(&sheet.rel_id) {
            let normalized = normalize_xl_target(target);
            if let Ok(sheet_xml) = read_zip_entry_limited(&mut archive, &normalized) {
                scan_worksheet_xml(&sheet_xml, &sheet.name, &mut blockers);
            }
        }
    }

    // 5. 使用 calamine（无视扩展名，直接基于文件流）交叉验证工作簿可读性
    {
        let cal_file = File::open(path)?;
        match Xlsx::new(BufReader::new(cal_file)) {
            Ok(wb) => {
                let cal_names = wb.sheet_names();
                if cal_names.is_empty() && blockers.is_empty() {
                    blockers.push(XlsxBlocker {
                        kind: XlsxBlockerKind::NoVisibleSheet,
                        location: "calamine".to_string(),
                        detail: "calamine 未能读取到任何工作表".to_string(),
                    });
                }
            }
            Err(err) => {
                blockers.push(XlsxBlocker {
                    kind: XlsxBlockerKind::InvalidContainer,
                    location: "calamine".to_string(),
                    detail: format!("calamine 打开工作簿失败: {err}"),
                });
            }
        }
    }

    let selected_sheet = if visible_sheets.len() == 1 {
        Some(visible_sheets[0].clone())
    } else {
        None
    };

    let can_replay = blockers.is_empty() && selected_sheet.is_some();

    Ok(XlsxPreflightReport {
        source_digest,
        can_replay,
        visible_sheets,
        hidden_sheets,
        selected_sheet,
        blockers,
    })
}

fn read_zip_entry_limited(
    archive: &mut ZipArchive<BufReader<File>>,
    name: &str,
) -> Result<String, String> {
    let entry = archive
        .by_name(name)
        .map_err(|e| format!("读取部件 {name} 失败: {e}"))?;
    if entry.size() > MAX_XML_ENTRY_BYTES {
        return Err(format!("部件 {name} 大小 {} 超出预检限制", entry.size()));
    }
    let mut buf = String::new();
    let mut limited = entry.take(MAX_XML_ENTRY_BYTES + 1);
    limited
        .read_to_string(&mut buf)
        .map_err(|e| format!("解码 XML {name} 失败: {e}"))?;
    if buf.len() as u64 > MAX_XML_ENTRY_BYTES {
        return Err(format!("部件 {name} 解压体积超出预检限制"));
    }
    Ok(buf)
}

fn normalize_xl_target(target: &str) -> String {
    let trimmed = target.trim_start_matches('/');
    if trimmed.starts_with("xl/") {
        trimmed.to_string()
    } else {
        format!("xl/{trimmed}")
    }
}

fn parse_workbook_xml(xml: &str) -> (Vec<SheetMeta>, bool) {
    let mut reader = XmlReader::from_str(xml);
    let mut sheets = Vec::new();
    let mut has_ext_refs = false;

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) => {
                let qname = e.name();
                let local = local_name(qname.as_ref());
                if local == b"sheet" {
                    let mut name = String::new();
                    let mut state = String::new();
                    let mut rel_id = String::new();
                    for attr in e.attributes().flatten() {
                        let key = local_name(attr.key.as_ref());
                        let val = attr.unescape_value().unwrap_or_default().into_owned();
                        if key == b"name" {
                            name = val;
                        } else if key == b"state" {
                            state = val;
                        } else if key == b"id" {
                            rel_id = val;
                        }
                    }
                    if !name.is_empty() {
                        sheets.push(SheetMeta {
                            name,
                            state,
                            rel_id,
                        });
                    }
                } else if local == b"externalReferences" || local == b"externalReference" {
                    has_ext_refs = true;
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }

    (sheets, has_ext_refs)
}

fn parse_rels_targets(xml: &str) -> BTreeMap<String, String> {
    let mut reader = XmlReader::from_str(xml);
    let mut map = BTreeMap::new();
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) => {
                if local_name(e.name().as_ref()) == b"Relationship" {
                    let mut id = String::new();
                    let mut target = String::new();
                    for attr in e.attributes().flatten() {
                        let key = local_name(attr.key.as_ref());
                        let val = attr.unescape_value().unwrap_or_default().into_owned();
                        if key == b"Id" {
                            id = val;
                        } else if key == b"Target" {
                            target = val;
                        }
                    }
                    if !id.is_empty() && !target.is_empty() {
                        map.insert(id, target);
                    }
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    map
}

fn scan_rels_for_external(xml: &str, rels_path: &str, blockers: &mut Vec<XlsxBlocker>) {
    let mut reader = XmlReader::from_str(xml);
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) => {
                if local_name(e.name().as_ref()) == b"Relationship" {
                    let mut target_mode = String::new();
                    let mut target = String::new();
                    let mut rel_type = String::new();
                    for attr in e.attributes().flatten() {
                        let key = local_name(attr.key.as_ref());
                        let val = attr.unescape_value().unwrap_or_default().into_owned();
                        if key == b"TargetMode" {
                            target_mode = val;
                        } else if key == b"Target" {
                            target = val;
                        } else if key == b"Type" {
                            rel_type = val;
                        }
                    }
                    if target_mode.eq_ignore_ascii_case("external")
                        || rel_type.to_ascii_lowercase().contains("externallink")
                    {
                        blockers.push(XlsxBlocker {
                            kind: XlsxBlockerKind::ExternalLink,
                            location: format!("{rels_path} -> {target}"),
                            detail: format!("检测到外部关系引用（TargetMode={target_mode}）"),
                        });
                    }
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
}

fn scan_worksheet_xml(xml: &str, sheet_name: &str, blockers: &mut Vec<XlsxBlocker>) {
    let mut reader = XmlReader::from_str(xml);
    let mut current_cell_ref = String::new();

    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let qname = e.name();
                let local = local_name(qname.as_ref());
                match local {
                    b"c" => {
                        current_cell_ref.clear();
                        for attr in e.attributes().flatten() {
                            if local_name(attr.key.as_ref()) == b"r" {
                                current_cell_ref =
                                    attr.unescape_value().unwrap_or_default().into_owned();
                            }
                        }
                    }
                    b"f" => {
                        let loc = if current_cell_ref.is_empty() {
                            sheet_name.to_string()
                        } else {
                            format!("{sheet_name}!{current_cell_ref}")
                        };
                        blockers.push(XlsxBlocker {
                            kind: XlsxBlockerKind::Formula,
                            location: loc,
                            detail: "检测到单元格公式，首版仅接受纯值工作表重放".to_string(),
                        });
                    }
                    b"row" => {
                        let mut row_num = String::new();
                        let mut hidden = false;
                        for attr in e.attributes().flatten() {
                            let k = local_name(attr.key.as_ref());
                            let v = attr.unescape_value().unwrap_or_default();
                            if k == b"r" {
                                row_num = v.into_owned();
                            } else if k == b"hidden" && (v == "1" || v.eq_ignore_ascii_case("true"))
                            {
                                hidden = true;
                            }
                        }
                        if hidden {
                            blockers.push(XlsxBlocker {
                                kind: XlsxBlockerKind::HiddenRowsOrCols,
                                location: format!("{sheet_name}!row:{row_num}"),
                                detail: "检测到隐藏数据行，首版阻断重放".to_string(),
                            });
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::Empty(e)) => {
                let qname = e.name();
                let local = local_name(qname.as_ref());
                match local {
                    b"f" => {
                        let loc = if current_cell_ref.is_empty() {
                            sheet_name.to_string()
                        } else {
                            format!("{sheet_name}!{current_cell_ref}")
                        };
                        blockers.push(XlsxBlocker {
                            kind: XlsxBlockerKind::Formula,
                            location: loc,
                            detail: "检测到单元格公式，首版仅接受纯值工作表重放".to_string(),
                        });
                    }
                    b"mergeCell" => {
                        let mut mref = String::new();
                        for attr in e.attributes().flatten() {
                            if local_name(attr.key.as_ref()) == b"ref" {
                                mref = attr.unescape_value().unwrap_or_default().into_owned();
                            }
                        }
                        blockers.push(XlsxBlocker {
                            kind: XlsxBlockerKind::MergedCells,
                            location: format!("{sheet_name}!{mref}"),
                            detail: "检测到合并单元格区域，首版阻断重放".to_string(),
                        });
                    }
                    b"col" => {
                        let mut min_c = String::new();
                        let mut max_c = String::new();
                        let mut hidden = false;
                        for attr in e.attributes().flatten() {
                            let k = local_name(attr.key.as_ref());
                            let v = attr.unescape_value().unwrap_or_default();
                            if k == b"min" {
                                min_c = v.into_owned();
                            } else if k == b"max" {
                                max_c = v.into_owned();
                            } else if k == b"hidden" && (v == "1" || v.eq_ignore_ascii_case("true"))
                            {
                                hidden = true;
                            }
                        }
                        if hidden {
                            blockers.push(XlsxBlocker {
                                kind: XlsxBlockerKind::HiddenRowsOrCols,
                                location: format!("{sheet_name}!col:{min_c}-{max_c}"),
                                detail: "检测到隐藏列，首版阻断重放".to_string(),
                            });
                        }
                    }
                    b"row" => {
                        let mut row_num = String::new();
                        let mut hidden = false;
                        for attr in e.attributes().flatten() {
                            let k = local_name(attr.key.as_ref());
                            let v = attr.unescape_value().unwrap_or_default();
                            if k == b"r" {
                                row_num = v.into_owned();
                            } else if k == b"hidden" && (v == "1" || v.eq_ignore_ascii_case("true"))
                            {
                                hidden = true;
                            }
                        }
                        if hidden {
                            blockers.push(XlsxBlocker {
                                kind: XlsxBlockerKind::HiddenRowsOrCols,
                                location: format!("{sheet_name}!row:{row_num}"),
                                detail: "检测到隐藏数据行，首版阻断重放".to_string(),
                            });
                        }
                    }
                    _ => {}
                }
            }
            Ok(Event::End(e)) => {
                if local_name(e.name().as_ref()) == b"c" {
                    current_cell_ref.clear();
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
}

fn local_name(raw: &[u8]) -> &[u8] {
    match raw.iter().rposition(|&b| b == b':') {
        Some(pos) => &raw[pos + 1..],
        None => raw,
    }
}
