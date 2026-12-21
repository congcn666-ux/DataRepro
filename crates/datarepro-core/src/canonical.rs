//! 规范值转换、显式规范化与无歧义复合键构造（D1-12）。
//!
//! 约束（对齐 docs/04.md 与 F04）：
//! - 先按字段规则类型转换，再应用显式启用的规范化；
//! - 四类空值/零值（Missing、Null、空文本 `""`、零 `0`/`0.00`）严格互不混淆；
//! - 十进制金额从严格十进制文本构造，显式检查范围与溢出，禁用浮点近似；
//! - 日期/时间严格按配置格式解释，绝不依据本机区域自动猜测；
//! - 非法值保留原始文本和诊断错误，绝不静默补零或转空；
//! - 复合键使用带类型标签与精确字节长度前缀的元组编码，彻底消除分隔符注入歧义。

use std::collections::BTreeMap;
use std::str::FromStr;

use chrono::{DateTime, NaiveDate, NaiveDateTime};
use rust_decimal::prelude::RoundingStrategy;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;

use crate::contract::{is_valid_decimal_string, FieldType, TypedValue};
use crate::rules::{DecimalSpec, FieldRuleSpec, RoundingMode, TextNormalization};
use crate::tabular::CellRawValue;

/// 规范化后的强类型业务值（四类空值/零值严格区分）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum CanonicalValue {
    Text(String),
    Integer(i64),
    Decimal(Decimal),
    Boolean(bool),
    Date(String),
    DateTime(String),
    Null,
    Missing,
}

impl CanonicalValue {
    /// 用于展示与诊断的规范字符串（不用于跨类型相等判定）。
    pub fn display_string(&self) -> String {
        match self {
            Self::Text(s) => s.clone(),
            Self::Integer(i) => i.to_string(),
            Self::Decimal(d) => d.to_string(),
            Self::Boolean(b) => b.to_string(),
            Self::Date(s) => s.clone(),
            Self::DateTime(s) => s.clone(),
            Self::Null => "<null>".to_string(),
            Self::Missing => "<missing>".to_string(),
        }
    }

    /// 转换为精确十进制数值（若为 Integer 或 Decimal）。
    pub fn as_decimal(&self) -> Option<Decimal> {
        match self {
            Self::Integer(i) => Some(Decimal::from(*i)),
            Self::Decimal(d) => Some(*d),
            _ => None,
        }
    }
}

/// 字段转换或规范化错误（保留原值，绝不补零）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValueConversionError {
    pub field: String,
    pub raw_value: String,
    pub code: String,
    pub message: String,
}

/// 无歧义长度前缀复合键（严格保序、区分类型与字节边界）。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct CompositeKey {
    pub token: String,
}

/// 无效键诊断原因。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InvalidKeyError {
    pub key_field: String,
    pub code: String,
    pub message: String,
}

impl CompositeKey {
    /// 根据已转换的规范值列表构造无歧义复合键。
    ///
    /// - 任一键字段为 `Missing`、`Null` 或空文本 `Text("")` 均判为无效键；
    /// - 每个键组件按 `<type_tag>:<byte_len>:<canonical_bytes>` 编码，确保 `("a|b", "c")` 与 `("a", "b|c")` 永不碰撞；
    /// - `Text("00123")` 与 `Text("123")`、`Integer(123)` 永不碰撞。
    pub fn build(
        key_fields: &[String],
        values: &BTreeMap<String, CanonicalValue>,
    ) -> Result<Self, InvalidKeyError> {
        if key_fields.is_empty() {
            return Err(InvalidKeyError {
                key_field: String::new(),
                code: "EMPTY_KEY_SPEC".to_string(),
                message: "未定义业务键字段".to_string(),
            });
        }

        let mut parts = Vec::with_capacity(key_fields.len() + 1);
        parts.push(key_fields.len().to_string());

        for field in key_fields {
            let val = values.get(field).unwrap_or(&CanonicalValue::Missing);
            match val {
                CanonicalValue::Missing => {
                    return Err(InvalidKeyError {
                        key_field: field.clone(),
                        code: "KEY_FIELD_MISSING".to_string(),
                        message: format!("业务键字段 `{field}` 缺失"),
                    });
                }
                CanonicalValue::Null => {
                    return Err(InvalidKeyError {
                        key_field: field.clone(),
                        code: "KEY_FIELD_NULL".to_string(),
                        message: format!("业务键字段 `{field}` 为空值 null"),
                    });
                }
                CanonicalValue::Text(s) if s.is_empty() => {
                    return Err(InvalidKeyError {
                        key_field: field.clone(),
                        code: "KEY_FIELD_EMPTY_TEXT".to_string(),
                        message: format!("业务键字段 `{field}` 为空文本"),
                    });
                }
                CanonicalValue::Text(s) => parts.push(format!("T:{}:{}", s.len(), s)),
                CanonicalValue::Integer(i) => {
                    let s = i.to_string();
                    parts.push(format!("I:{}:{}", s.len(), s));
                }
                CanonicalValue::Decimal(d) => {
                    let s = d.normalize().to_string();
                    parts.push(format!("D:{}:{}", s.len(), s));
                }
                CanonicalValue::Boolean(b) => {
                    let s = if *b { "1" } else { "0" };
                    parts.push(format!("B:1:{s}"));
                }
                CanonicalValue::Date(s) => parts.push(format!("DT:{}:{}", s.len(), s)),
                CanonicalValue::DateTime(s) => parts.push(format!("TS:{}:{}", s.len(), s)),
            }
        }

        Ok(Self {
            token: parts.join(";"),
        })
    }

    /// 无歧义解码长度前缀复合键中的各组件文本值（失败返回 None）。
    pub fn decode_component_values(token: &str) -> Option<Vec<String>> {
        let semi = token.find(';')?;
        let count: usize = token[..semi].parse().ok()?;
        let mut rest = &token[semi + 1..];
        let mut out = Vec::with_capacity(count);
        for idx in 0..count {
            let tag_sep = rest.find(':')?;
            let after_tag = &rest[tag_sep + 1..];
            let len_sep = after_tag.find(':')?;
            let byte_len: usize = after_tag[..len_sep].parse().ok()?;
            let payload_start = &after_tag[len_sep + 1..];
            if payload_start.len() < byte_len {
                return None;
            }
            let value = &payload_start[..byte_len];
            out.push(value.to_string());
            rest = &payload_start[byte_len..];
            if idx + 1 < count {
                rest = rest.strip_prefix(';')?;
            }
        }
        if !rest.is_empty() {
            return None;
        }
        Some(out)
    }
}

/// 将 `TypedValue`（来自协议记录 `records.jsonl`）按字段规则转换并规范化。
pub fn canonicalize_typed_value(
    raw: Option<&TypedValue>,
    spec: &FieldRuleSpec,
) -> Result<CanonicalValue, ValueConversionError> {
    match raw {
        None | Some(TypedValue::Missing) => Ok(CanonicalValue::Missing),
        Some(TypedValue::Null) => Ok(CanonicalValue::Null),
        Some(TypedValue::Text(s)) => {
            if spec.null_markers.iter().any(|m| m == s) {
                return Ok(CanonicalValue::Null);
            }
            convert_from_text(s, spec)
        }
        Some(TypedValue::Integer(i)) => match spec.field_type {
            FieldType::Integer => Ok(CanonicalValue::Integer(*i)),
            FieldType::Decimal => {
                let d = apply_decimal_spec(Decimal::from(*i), spec.decimal.as_ref());
                Ok(CanonicalValue::Decimal(d))
            }
            FieldType::Text => Ok(CanonicalValue::Text(apply_text_norm(
                &i.to_string(),
                &spec.text_norm,
            ))),
            other => Err(ValueConversionError {
                field: spec.canonical_name.clone(),
                raw_value: i.to_string(),
                code: "TYPE_MISMATCH".to_string(),
                message: format!("整数值无法隐式转换为目标类型 `{other:?}`"),
            }),
        },
        Some(TypedValue::Decimal(s)) => match spec.field_type {
            FieldType::Decimal => parse_strict_decimal(s, spec),
            FieldType::Text => Ok(CanonicalValue::Text(apply_text_norm(s, &spec.text_norm))),
            FieldType::Integer => parse_strict_integer(s, spec),
            other => Err(ValueConversionError {
                field: spec.canonical_name.clone(),
                raw_value: s.clone(),
                code: "TYPE_MISMATCH".to_string(),
                message: format!("十进制值无法隐式转换为目标类型 `{other:?}`"),
            }),
        },
        Some(TypedValue::Boolean(b)) => match spec.field_type {
            FieldType::Boolean => Ok(CanonicalValue::Boolean(*b)),
            FieldType::Text => Ok(CanonicalValue::Text(apply_text_norm(
                if *b { "true" } else { "false" },
                &spec.text_norm,
            ))),
            other => Err(ValueConversionError {
                field: spec.canonical_name.clone(),
                raw_value: b.to_string(),
                code: "TYPE_MISMATCH".to_string(),
                message: format!("布尔值无法隐式转换为目标类型 `{other:?}`"),
            }),
        },
        Some(TypedValue::Date(s)) => match spec.field_type {
            FieldType::Date => parse_strict_date(s, spec),
            FieldType::Text => Ok(CanonicalValue::Text(apply_text_norm(s, &spec.text_norm))),
            other => Err(ValueConversionError {
                field: spec.canonical_name.clone(),
                raw_value: s.clone(),
                code: "TYPE_MISMATCH".to_string(),
                message: format!("日期值无法隐式转换为目标类型 `{other:?}`"),
            }),
        },
        Some(TypedValue::DateTime(s)) => match spec.field_type {
            FieldType::DateTime => parse_strict_datetime(s, spec),
            FieldType::Text => Ok(CanonicalValue::Text(apply_text_norm(s, &spec.text_norm))),
            other => Err(ValueConversionError {
                field: spec.canonical_name.clone(),
                raw_value: s.clone(),
                code: "TYPE_MISMATCH".to_string(),
                message: format!("日期时间值无法隐式转换为目标类型 `{other:?}`"),
            }),
        },
    }
}

/// 将表格原始单元格 `CellRawValue`（来自 CSV/XLSX）按字段规则转换并规范化。
pub fn canonicalize_raw_cell(
    raw: Option<&CellRawValue>,
    spec: &FieldRuleSpec,
) -> Result<CanonicalValue, ValueConversionError> {
    let typed = match raw {
        None => return Ok(CanonicalValue::Missing),
        Some(CellRawValue::Null) => return Ok(CanonicalValue::Null),
        Some(CellRawValue::Text { value }) => TypedValue::Text(value.clone()),
        Some(CellRawValue::Integer { value, .. }) => TypedValue::Integer(*value),
        Some(CellRawValue::Number { value_text, .. }) => TypedValue::Decimal(value_text.clone()),
        Some(CellRawValue::Boolean { value }) => TypedValue::Boolean(*value),
        Some(CellRawValue::DateTimeSerial { serial, .. }) => TypedValue::Text(serial.to_string()),
    };
    canonicalize_typed_value(Some(&typed), spec)
}

fn convert_from_text(
    s: &str,
    spec: &FieldRuleSpec,
) -> Result<CanonicalValue, ValueConversionError> {
    match spec.field_type {
        FieldType::Text => Ok(CanonicalValue::Text(apply_text_norm(s, &spec.text_norm))),
        FieldType::Integer => parse_strict_integer(s, spec),
        FieldType::Decimal => parse_strict_decimal(s, spec),
        FieldType::Boolean => match s.trim().to_ascii_lowercase().as_str() {
            "true" | "1" => Ok(CanonicalValue::Boolean(true)),
            "false" | "0" => Ok(CanonicalValue::Boolean(false)),
            _ => Err(ValueConversionError {
                field: spec.canonical_name.clone(),
                raw_value: s.to_string(),
                code: "INVALID_BOOLEAN".to_string(),
                message: format!("无法将 `{s}` 严格解析为布尔值"),
            }),
        },
        FieldType::Date => parse_strict_date(s, spec),
        FieldType::DateTime => parse_strict_datetime(s, spec),
    }
}

fn apply_text_norm(s: &str, norm: &TextNormalization) -> String {
    let mut out = if norm.unicode_nfc {
        s.nfc().collect::<String>()
    } else {
        s.to_string()
    };
    if norm.trim_whitespace {
        out = out.trim().to_string();
    }
    if norm.ascii_case_fold {
        out = out.to_ascii_lowercase();
    }
    out
}

fn parse_strict_integer(
    s: &str,
    spec: &FieldRuleSpec,
) -> Result<CanonicalValue, ValueConversionError> {
    if s.is_empty() || s.trim() != s {
        return Err(ValueConversionError {
            field: spec.canonical_name.clone(),
            raw_value: s.to_string(),
            code: "INVALID_INTEGER".to_string(),
            message: format!(
                "字段 `{}` 的值 `{s}` 不是严格整数（不自动补零）",
                spec.canonical_name
            ),
        });
    }
    s.parse::<i64>()
        .map(CanonicalValue::Integer)
        .map_err(|e| ValueConversionError {
            field: spec.canonical_name.clone(),
            raw_value: s.to_string(),
            code: "INVALID_OR_OVERFLOW_INTEGER".to_string(),
            message: format!("整数解析失败或溢出: {e}"),
        })
}

fn parse_strict_decimal(
    s: &str,
    spec: &FieldRuleSpec,
) -> Result<CanonicalValue, ValueConversionError> {
    if !is_valid_decimal_string(s) {
        return Err(ValueConversionError {
            field: spec.canonical_name.clone(),
            raw_value: s.to_string(),
            code: "INVALID_DECIMAL".to_string(),
            message: format!(
                "字段 `{}` 的值 `{s}` 不是合法十进制数（保留原值不补零）",
                spec.canonical_name
            ),
        });
    }
    let parsed = Decimal::from_str(s).map_err(|e| ValueConversionError {
        field: spec.canonical_name.clone(),
        raw_value: s.to_string(),
        code: "DECIMAL_OVERFLOW".to_string(),
        message: format!("十进制数超出可表示范围或溢出: {e}"),
    })?;
    Ok(CanonicalValue::Decimal(apply_decimal_spec(
        parsed,
        spec.decimal.as_ref(),
    )))
}

/// 按声明的精度和舍入策略规范化十进制数值。
pub fn apply_decimal_spec(val: Decimal, spec: Option<&DecimalSpec>) -> Decimal {
    match spec {
        Some(ds) => {
            let strategy = match ds.rounding {
                RoundingMode::HalfUp => RoundingStrategy::MidpointAwayFromZero,
                RoundingMode::HalfEven => RoundingStrategy::MidpointNearestEven,
                RoundingMode::Truncate => RoundingStrategy::ToZero,
            };
            val.round_dp_with_strategy(ds.scale, strategy)
        }
        None => val,
    }
}

fn parse_strict_date(
    s: &str,
    spec: &FieldRuleSpec,
) -> Result<CanonicalValue, ValueConversionError> {
    let fmt = spec
        .date_format
        .as_deref()
        .filter(|f| !f.trim().is_empty())
        .ok_or_else(|| ValueConversionError {
            field: spec.canonical_name.clone(),
            raw_value: s.to_string(),
            code: "MISSING_DATE_FORMAT".to_string(),
            message: "缺少显式 date_format 配置，禁止按本机区域猜测日期".to_string(),
        })?;

    NaiveDate::parse_from_str(s, fmt)
        .map(|d| CanonicalValue::Date(d.format("%Y-%m-%d").to_string()))
        .map_err(|e| ValueConversionError {
            field: spec.canonical_name.clone(),
            raw_value: s.to_string(),
            code: "INVALID_DATE".to_string(),
            message: format!("值 `{s}` 不符合声明的日期格式 `{fmt}`: {e}"),
        })
}

fn parse_strict_datetime(
    s: &str,
    spec: &FieldRuleSpec,
) -> Result<CanonicalValue, ValueConversionError> {
    let fmt = spec
        .date_format
        .as_deref()
        .filter(|f| !f.trim().is_empty())
        .ok_or_else(|| ValueConversionError {
            field: spec.canonical_name.clone(),
            raw_value: s.to_string(),
            code: "MISSING_DATE_FORMAT".to_string(),
            message: "缺少显式 date_format 配置，禁止按本机区域猜测时间".to_string(),
        })?;

    if fmt.eq_ignore_ascii_case("rfc3339") {
        return DateTime::parse_from_rfc3339(s)
            .map(|dt| CanonicalValue::DateTime(dt.to_utc().to_rfc3339()))
            .map_err(|e| ValueConversionError {
                field: spec.canonical_name.clone(),
                raw_value: s.to_string(),
                code: "INVALID_DATETIME".to_string(),
                message: format!("值 `{s}` 不符合 RFC3339 时间格式: {e}"),
            });
    }

    if let Ok(dt) = DateTime::parse_from_str(s, fmt) {
        return Ok(CanonicalValue::DateTime(dt.to_utc().to_rfc3339()));
    }
    if let Ok(ndt) = NaiveDateTime::parse_from_str(s, fmt) {
        return Ok(CanonicalValue::DateTime(
            ndt.format("%Y-%m-%dT%H:%M:%S").to_string(),
        ));
    }

    Err(ValueConversionError {
        field: spec.canonical_name.clone(),
        raw_value: s.to_string(),
        code: "INVALID_DATETIME".to_string(),
        message: format!("值 `{s}` 不符合声明的日期时间格式 `{fmt}`"),
    })
}
