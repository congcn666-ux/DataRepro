//! 统一表格读取与行坐标抽象（供 CSV 与 XLSX 读取、剖析与重建共用，F02/F03）。

use serde::{Deserialize, Serialize};

/// 单元格原始语义值（严格区分文本、数值、显式空值、空文本与格式风险）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CellRawValue {
    /// 原始文本值（如 CSV `"00123"` 或 XLSX 文本单元格；空文本为 `Text("")`）。
    Text { value: String },
    /// 原始整数单元格。
    Integer {
        value: i64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        number_format: Option<String>,
        #[serde(default)]
        leading_zero_format_risk: bool,
    },
    /// 原始浮点/通用数字单元格（保留文本形态、原始格式与补零显示风险）。
    Number {
        value_text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        number_format: Option<String>,
        #[serde(default)]
        leading_zero_format_risk: bool,
    },
    /// 布尔单元格。
    Boolean { value: bool },
    /// XLSX 日期/时间序列值（带原始格式串以便识别歧义）。
    DateTimeSerial {
        serial: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        number_format: Option<String>,
    },
    /// 显式空值（XLSX 空单元格或命中 CSV 显式空值标记）。
    Null,
}

impl CellRawValue {
    pub fn text(s: impl Into<String>) -> Self {
        Self::Text { value: s.into() }
    }

    pub fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }

    pub fn is_empty_or_null(&self) -> bool {
        match self {
            Self::Null => true,
            Self::Text { value } => value.is_empty(),
            _ => false,
        }
    }

    /// 获取可读的文本表示（仅用于展示或剖析，不用于隐式修改单元格类型）。
    pub fn display_text(&self) -> Option<String> {
        match self {
            Self::Text { value } => Some(value.clone()),
            Self::Integer { value, .. } => Some(value.to_string()),
            Self::Number { value_text, .. } => Some(value_text.clone()),
            Self::Boolean { value } => Some(value.to_string()),
            Self::DateTimeSerial { serial, .. } => Some(serial.to_string()),
            Self::Null => None,
        }
    }
}

/// 一条已解析的数据行（保留逻辑序号、物理起止行与原始单元格序列）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TabularRow {
    /// 1-based 逻辑数据记录号（不含表头）。
    pub logical_row: u64,
    /// 1-based 物理起始行号（表头通常占物理第 1 行）。
    pub physical_start_row: u64,
    /// 1-based 物理结束行号（跨行 CSV 字段时大于起始行）。
    pub physical_end_row: u64,
    /// 是否为空行（中间空行在重放中保留，不静默删除）。
    pub is_blank_row: bool,
    /// 按表头列顺序排列的原始单元格值。
    pub cells: Vec<CellRawValue>,
}

/// CSV 解析选项（显式保存，绑定缓存与候选重建）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CsvReadOptions {
    pub delimiter: u8,
    pub quote: u8,
    pub escape: Option<u8>,
    pub double_quote: bool,
    /// 显式空值标记；默认空列表（CSV 空字段默认是空文本 `""` 而非 `Null`）。
    #[serde(default)]
    pub null_markers: Vec<String>,
}

impl Default for CsvReadOptions {
    fn default() -> Self {
        Self {
            delimiter: b',',
            quote: b'"',
            escape: None,
            double_quote: true,
            null_markers: Vec::new(),
        }
    }
}

/// 表格表头与元数据摘要。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TabularHeaderInfo {
    pub sheet_name: Option<String>,
    pub columns: Vec<String>,
    pub has_utf8_bom: bool,
    pub header_physical_start_row: u64,
    pub header_physical_end_row: u64,
}
