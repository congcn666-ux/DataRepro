//! D7-02：一致替换并重建纯数据文件（F12，覆盖 F12-T01）。
//!
//! 保留原样本字节不变，使用本次样本专用内存映射替换用户显式选中的非关键列，
//! 写出纯数据 CSV / XLSX（剥离工作簿作者/批注/自定义属性等无关元信息），
//! 逐字段重读验证，并在检测到选定原文或映射表随包输出时阻止发布。

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use datarepro_core::contract::FieldType;
use datarepro_core::rules::CompareContract;
use datarepro_core::sanitize_copy::{
    apply_consistent_replacements, verify_reread_sanitized_rows, SampleReplacementSession,
    SanitizeAuditFinding, SanitizeColumnStats,
};
use datarepro_core::sanitize_policy::{
    analyze_replace_policy, validate_replace_selection, RemainingSensitivityPreview,
    SanitizePolicyPlan, SanitizeSelectionRejection, TemplateDependencySpec,
};
use datarepro_core::tabular::{CellRawValue, CsvReadOptions, TabularRow};
use datarepro_core::target::FrozenTarget;
use rust_xlsxwriter::{Format, Workbook};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::csv_reader::CsvStreamReader;
use crate::hash::sha256_file_prefixed;
use crate::xlsx_reader::read_xlsx_rows;

#[derive(Debug, Error)]
pub enum SanitizeCopyError {
    #[error("脱敏副本不能覆盖原样本: {0}")]
    WouldOverwriteOriginal(String),
    #[error("目标副本文件已存在，拒绝覆盖: {0}")]
    OutputExists(String),
    #[error("字段选择被依赖保护拒绝: {}", format_rejections(.0))]
    SelectionRejected(Vec<SanitizeSelectionRejection>),
    #[error("不支持的样本文件格式: {0}")]
    UnsupportedFormat(String),
    #[error("读取或重建样本失败: {0}")]
    Process(String),
    #[error("逐字段重读或防泄漏校验失败，已阻止发布: {}", format_findings(.0))]
    PublishBlocked(Vec<SanitizeAuditFinding>),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

fn format_rejections(items: &[SanitizeSelectionRejection]) -> String {
    items
        .iter()
        .map(|r| format!("{}({})：{}", r.column, r.classification, r.reason))
        .collect::<Vec<_>>()
        .join("；")
}

fn format_findings(items: &[SanitizeAuditFinding]) -> String {
    items
        .iter()
        .map(|f| format!("{}@{}：{}", f.kind, f.location, f.message))
        .collect::<Vec<_>>()
        .join("；")
}

/// 生成脱敏纯数据副本的请求。
#[derive(Debug, Clone)]
pub struct SanitizeCopyRequest {
    pub original_path: PathBuf,
    pub output_path: PathBuf,
    pub contract: CompareContract,
    pub target: FrozenTarget,
    pub template_deps: Option<TemplateDependencySpec>,
    pub selected_columns: Vec<String>,
    pub csv_options: CsvReadOptions,
}

/// 脱敏副本生成报告（绝不含任何原值或映射明细）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SanitizeCopyReport {
    pub original_digest: String,
    pub output_path: PathBuf,
    pub output_digest: String,
    pub format: String,
    pub row_count: u64,
    pub selected_columns: Vec<String>,
    pub column_stats: Vec<SanitizeColumnStats>,
    pub policy: SanitizePolicyPlan,
    pub remaining_sensitivity: RemainingSensitivityPreview,
    pub metadata_stripped: bool,
    pub reread_verified: bool,
    pub mapping_exported: bool,
}

/// 内部构建结果：包含可对外输出的 `report` 及仅留在内存中用于交付防泄漏审计的原文列表。
#[derive(Debug)]
pub struct SanitizeCopyBuild {
    pub report: SanitizeCopyReport,
    replaced_originals_in_memory: Vec<String>,
}

impl SanitizeCopyBuild {
    /// 对交付目录执行发布前防泄漏审计（仅内存中比对，不输出原值）。
    pub fn audit_delivery_dir(&self, delivery_dir: &Path) -> Result<(), SanitizeCopyError> {
        audit_delivery_bundle(delivery_dir, &self.replaced_originals_in_memory)
    }

    /// 供同进程内部审计复用的非空已替换原文切片。
    pub fn replaced_originals(&self) -> &[String] {
        &self.replaced_originals_in_memory
    }
}

/// 在不修改原样本的前提下，一致替换选中列并重建纯数据文件，逐字段重读校验。
pub fn build_sanitized_copy(
    req: &SanitizeCopyRequest,
) -> Result<SanitizeCopyBuild, SanitizeCopyError> {
    if same_path(&req.original_path, &req.output_path) {
        return Err(SanitizeCopyError::WouldOverwriteOriginal(
            req.output_path.display().to_string(),
        ));
    }
    if req.output_path.exists() {
        return Err(SanitizeCopyError::OutputExists(
            req.output_path.display().to_string(),
        ));
    }

    let original_digest =
        sha256_file_prefixed(&req.original_path).map_err(SanitizeCopyError::Process)?;
    let is_xlsx = is_xlsx_path(&req.original_path);
    let out_is_xlsx = is_xlsx_path(&req.output_path);
    if is_xlsx != out_is_xlsx {
        return Err(SanitizeCopyError::UnsupportedFormat(
            "脱敏副本扩展名必须与原样本一致（.csv 对 .csv，.xlsx 对 .xlsx）".into(),
        ));
    }

    let (headers, sheet_name, original_rows) = if is_xlsx {
        let parsed = read_xlsx_rows(&req.original_path, None)
            .map_err(|e| SanitizeCopyError::Process(e.to_string()))?;
        (parsed.header.columns, parsed.header.sheet_name, parsed.rows)
    } else {
        read_csv_all(&req.original_path, &req.csv_options)?
    };

    // 1. D7-01 策略分析与选择拦截
    let policy = analyze_replace_policy(
        &headers,
        &req.contract,
        &req.target,
        req.template_deps.as_ref(),
    );
    let remaining_sensitivity = validate_replace_selection(&policy, &req.selected_columns)
        .map_err(SanitizeCopyError::SelectionRejected)?;

    // 2. 定位选中列索引、类型与空值标记
    let header_pos: BTreeMap<&str, usize> = headers
        .iter()
        .enumerate()
        .map(|(i, h)| (h.as_str(), i))
        .collect();
    let field_map: BTreeMap<&str, &datarepro_core::rules::FieldRuleSpec> = req
        .contract
        .fields
        .iter()
        .map(|f| (f.canonical_name.as_str(), f))
        .collect();

    let mut selected_indices = BTreeSet::new();
    let mut col_types: BTreeMap<usize, FieldType> = BTreeMap::new();
    let mut col_null_markers: BTreeMap<usize, Vec<String>> = BTreeMap::new();

    for col_name in &remaining_sensitivity.selected_columns {
        if let Some(&idx) = header_pos.get(col_name.as_str()) {
            selected_indices.insert(idx);
            if let Some(canon) = req.contract.input_mapping.get(col_name) {
                if let Some(spec) = field_map.get(canon.as_str()) {
                    col_types.insert(idx, spec.field_type);
                    col_null_markers.insert(idx, spec.null_markers.clone());
                }
            }
        }
    }

    // 3. 本次样本专用内存映射执行一致替换（映射表绝不写盘）
    let mut session = SampleReplacementSession::new();
    let (expected_rows, column_stats) = apply_consistent_replacements(
        &headers,
        &original_rows,
        &selected_indices,
        &col_types,
        &col_null_markers,
        &mut session,
    );
    let replaced_originals = session.replaced_originals();

    // 4. 重建纯数据文件（不复制无关工作簿元信息，不输出映射表）
    if let Some(parent) = req.output_path.parent() {
        fs::create_dir_all(parent)?;
    }
    if is_xlsx {
        write_pure_xlsx(
            &req.output_path,
            sheet_name.as_deref(),
            &headers,
            &expected_rows,
        )?;
    } else {
        write_pure_csv(&req.output_path, &headers, &expected_rows, &req.csv_options)?;
    }

    // 5. 逐字段重读核对 + 原文防泄漏检查
    let reread_rows = if is_xlsx {
        let parsed = read_xlsx_rows(&req.output_path, None)
            .map_err(|e| SanitizeCopyError::Process(e.to_string()))?;
        if parsed.header.columns != headers {
            let _ = fs::remove_file(&req.output_path);
            return Err(SanitizeCopyError::PublishBlocked(vec![
                SanitizeAuditFinding {
                    kind: "header_mismatch".into(),
                    location: "header".into(),
                    message: "重读 XLSX 表头与原表不一致".into(),
                },
            ]));
        }
        parsed.rows
    } else {
        let (re_headers, _, rows) = read_csv_all(&req.output_path, &req.csv_options)?;
        if re_headers != headers {
            let _ = fs::remove_file(&req.output_path);
            return Err(SanitizeCopyError::PublishBlocked(vec![
                SanitizeAuditFinding {
                    kind: "header_mismatch".into(),
                    location: "header".into(),
                    message: "重读 CSV 表头与原表不一致".into(),
                },
            ]));
        }
        rows
    };

    let mut findings = verify_reread_sanitized_rows(
        &headers,
        &original_rows,
        &expected_rows,
        &reread_rows,
        &selected_indices,
        &col_null_markers,
        &replaced_originals,
    );

    // 对刚写出的单文件字节级防泄漏检查（避免 CSV 引号/XLSX 共享串表残留任何选定非空原值）
    if let Err(SanitizeCopyError::PublishBlocked(extra)) =
        audit_single_file_for_originals(&req.output_path, &replaced_originals)
    {
        findings.extend(extra);
    }

    if !findings.is_empty() {
        let _ = fs::remove_file(&req.output_path);
        return Err(SanitizeCopyError::PublishBlocked(findings));
    }

    // 6. 核对原样本字节未发生变化
    let after_digest =
        sha256_file_prefixed(&req.original_path).map_err(SanitizeCopyError::Process)?;
    if after_digest != original_digest {
        let _ = fs::remove_file(&req.output_path);
        return Err(SanitizeCopyError::Process(
            "脱敏重建后原样本摘要发生变化".into(),
        ));
    }

    let output_digest =
        sha256_file_prefixed(&req.output_path).map_err(SanitizeCopyError::Process)?;

    Ok(SanitizeCopyBuild {
        report: SanitizeCopyReport {
            original_digest,
            output_path: req.output_path.clone(),
            output_digest,
            format: if is_xlsx { "xlsx".into() } else { "csv".into() },
            row_count: expected_rows.len() as u64,
            selected_columns: remaining_sensitivity.selected_columns.clone(),
            column_stats,
            policy,
            remaining_sensitivity,
            metadata_stripped: true,
            reread_verified: true,
            mapping_exported: false,
        },
        replaced_originals_in_memory: replaced_originals,
    })
}

/// 交付包发布前防泄漏审计：
/// 若交付目录中出现任何映射表文件，或任何文本/数据文件中残留已选定替换的原文，立即阻止发布。
pub fn audit_delivery_bundle(
    bundle_dir: &Path,
    forbidden_originals: &[String],
) -> Result<(), SanitizeCopyError> {
    if !bundle_dir.is_dir() {
        return Err(SanitizeCopyError::Process(format!(
            "待审计交付目录不存在: {}",
            bundle_dir.display()
        )));
    }
    let mut findings = Vec::new();
    let mut stack = vec![bundle_dir.to_path_buf()];

    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let file_name = path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
                .to_ascii_lowercase();
            let rel = path
                .strip_prefix(bundle_dir)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");

            if is_forbidden_mapping_filename(&file_name) {
                findings.push(SanitizeAuditFinding {
                    kind: "mapping_file_exported".into(),
                    location: rel.clone(),
                    message: format!("检测到映射表文件 `{file_name}` 随交付包输出，已阻止发布"),
                });
            }

            if let Err(SanitizeCopyError::PublishBlocked(mut file_findings)) =
                audit_single_file_for_originals(&path, forbidden_originals)
            {
                for item in &mut file_findings {
                    item.location = rel.clone();
                }
                findings.extend(file_findings);
            }
        }
    }

    if !findings.is_empty() {
        return Err(SanitizeCopyError::PublishBlocked(findings));
    }
    Ok(())
}

fn is_forbidden_mapping_filename(lower_name: &str) -> bool {
    lower_name.contains("mapping")
        || lower_name.contains("origin-map")
        || lower_name.contains("replace-map")
        || lower_name.contains("replacement_map")
        || lower_name.contains("lookup_table")
}

fn audit_single_file_for_originals(
    path: &Path,
    forbidden_originals: &[String],
) -> Result<(), SanitizeCopyError> {
    let tokens: Vec<&str> = forbidden_originals
        .iter()
        .map(String::as_str)
        .filter(|s| !s.is_empty())
        .collect();
    if tokens.is_empty() {
        return Ok(());
    }

    let mut findings = Vec::new();
    let loc = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("file")
        .to_string();

    if is_xlsx_path(path) {
        if let Ok(parsed) = read_xlsx_rows(path, None) {
            'outer: for row in &parsed.rows {
                for cell in &row.cells {
                    if let Some(text) = cell.display_text() {
                        if tokens.iter().any(|tok| text == *tok) {
                            findings.push(SanitizeAuditFinding {
                                kind: "original_value_leaked".into(),
                                location: loc.clone(),
                                message: "在待发布 XLSX 副本单元格中检测到选定原文残留，已阻止发布"
                                    .into(),
                            });
                            break 'outer;
                        }
                    }
                }
            }
        }
    } else if let Ok(bytes) = fs::read(path) {
        let text = String::from_utf8_lossy(&bytes);
        if text.contains("\"replacement_map\"") || text.contains("\"original_to_replacement\"") {
            findings.push(SanitizeAuditFinding {
                kind: "mapping_content_exported".into(),
                location: loc.clone(),
                message: "在待发布文件中检测到映射表结构字段，已阻止发布".into(),
            });
        }
        if tokens.iter().any(|tok| text.contains(tok)) {
            findings.push(SanitizeAuditFinding {
                kind: "original_value_leaked".into(),
                location: loc,
                message: "在待发布文件中检测到选定原文残留，已阻止发布".into(),
            });
        }
    }

    if findings.is_empty() {
        Ok(())
    } else {
        Err(SanitizeCopyError::PublishBlocked(findings))
    }
}

type ParsedTable = (Vec<String>, Option<String>, Vec<TabularRow>);

fn read_csv_all(path: &Path, options: &CsvReadOptions) -> Result<ParsedTable, SanitizeCopyError> {
    let mut reader = CsvStreamReader::open_path(path, options.clone())
        .map_err(|e| SanitizeCopyError::Process(e.to_string()))?;
    let headers = reader.header().columns.clone();
    let mut rows = Vec::new();
    while let Some(row) = reader
        .next_row()
        .map_err(|e| SanitizeCopyError::Process(e.to_string()))?
    {
        rows.push(row);
    }
    Ok((headers, None, rows))
}

fn write_pure_csv(
    output: &Path,
    headers: &[String],
    rows: &[TabularRow],
    options: &CsvReadOptions,
) -> Result<(), SanitizeCopyError> {
    let mut writer = csv::WriterBuilder::new()
        .delimiter(options.delimiter)
        .quote(options.quote)
        .from_path(output)
        .map_err(|e| SanitizeCopyError::Process(e.to_string()))?;
    writer
        .write_record(headers)
        .map_err(|e| SanitizeCopyError::Process(e.to_string()))?;
    for row in rows {
        let cells: Vec<String> = if row.is_blank_row {
            vec![String::new(); headers.len()]
        } else {
            row.cells
                .iter()
                .map(|c| c.display_text().unwrap_or_default())
                .collect()
        };
        writer
            .write_record(&cells)
            .map_err(|e| SanitizeCopyError::Process(e.to_string()))?;
    }
    writer
        .flush()
        .map_err(|e| SanitizeCopyError::Process(e.to_string()))?;
    Ok(())
}

fn write_pure_xlsx(
    output: &Path,
    sheet_name: Option<&str>,
    headers: &[String],
    rows: &[TabularRow],
) -> Result<(), SanitizeCopyError> {
    // 新建空白 Workbook，不携带原工作簿作者、批注、自定义属性或外部链接等无关元信息
    let mut workbook = Workbook::new();
    let sheet = workbook.add_worksheet();
    if let Some(name) = sheet_name {
        sheet
            .set_name(name)
            .map_err(|e| SanitizeCopyError::Process(e.to_string()))?;
    }
    for (col, name) in headers.iter().enumerate() {
        sheet
            .write_string(0, col as u16, name)
            .map_err(|e| SanitizeCopyError::Process(e.to_string()))?;
    }
    for (idx, row) in rows.iter().enumerate() {
        let excel_row = (idx + 1) as u32;
        if row.is_blank_row {
            continue;
        }
        for (col, cell) in row.cells.iter().enumerate() {
            write_xlsx_cell(sheet, excel_row, col as u16, cell)?;
        }
    }
    workbook
        .save(output)
        .map_err(|e| SanitizeCopyError::Process(e.to_string()))?;
    Ok(())
}

fn write_xlsx_cell(
    sheet: &mut rust_xlsxwriter::Worksheet,
    row: u32,
    col: u16,
    cell: &CellRawValue,
) -> Result<(), SanitizeCopyError> {
    match cell {
        CellRawValue::Null => Ok(()),
        CellRawValue::Text { value } => {
            if value.is_empty() {
                Ok(())
            } else {
                sheet
                    .write_string(row, col, value)
                    .map(|_| ())
                    .map_err(|e| SanitizeCopyError::Process(e.to_string()))
            }
        }
        CellRawValue::Boolean { value } => sheet
            .write_boolean(row, col, *value)
            .map(|_| ())
            .map_err(|e| SanitizeCopyError::Process(e.to_string())),
        CellRawValue::Integer {
            value,
            number_format,
            ..
        } => if let Some(fmt) = number_format {
            let format = Format::new().set_num_format(fmt);
            sheet.write_number_with_format(row, col, *value as f64, &format)
        } else {
            sheet.write_number(row, col, *value as f64)
        }
        .map(|_| ())
        .map_err(|e| SanitizeCopyError::Process(e.to_string())),
        CellRawValue::Number {
            value_text,
            number_format,
            ..
        } => {
            let parsed = value_text
                .parse::<f64>()
                .map_err(|_| SanitizeCopyError::Process(format!("无法解析数值 {value_text}")))?;
            if let Some(fmt) = number_format {
                let format = Format::new().set_num_format(fmt);
                sheet.write_number_with_format(row, col, parsed, &format)
            } else {
                sheet.write_number(row, col, parsed)
            }
            .map(|_| ())
            .map_err(|e| SanitizeCopyError::Process(e.to_string()))
        }
        CellRawValue::DateTimeSerial {
            serial,
            number_format,
        } => if let Some(fmt) = number_format {
            let format = Format::new().set_num_format(fmt);
            sheet.write_number_with_format(row, col, *serial, &format)
        } else {
            sheet.write_number(row, col, *serial)
        }
        .map(|_| ())
        .map_err(|e| SanitizeCopyError::Process(e.to_string())),
    }
}

fn is_xlsx_path(path: &Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .map(|s| s.eq_ignore_ascii_case("xlsx"))
        .unwrap_or(false)
}

fn same_path(left: &Path, right: &Path) -> bool {
    match (left.canonicalize(), right.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => left == right,
    }
}
