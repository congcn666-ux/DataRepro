//! 首版（v1）外部导入器接入、交付清单、记录行与运行事件契约。
//!
//! 对齐 `docs/04.md`：
//! - 协议版本独立校验，主版本未知明确拒绝；
//! - 新增未知可选字段默认兼容，不改变既有业务结论；
//! - 金额与高精度十进制数强制使用十进制字符串表示，严禁以 JSON 浮点数传入；
//! - 明确区分真实提交导出（`CommittedImport`）与外部导出文件（`ExternalExport`）。

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

use crate::{ADAPTER_PROTOCOL_VERSION, PROJECT_PROTOCOL_VERSION};

/// 结构化契约校验违规项，精确到字段路径。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContractViolation {
    pub field_path: String,
    pub code: String,
    pub message: String,
}

impl ContractViolation {
    pub fn new(
        field_path: impl Into<String>,
        code: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            field_path: field_path.into(),
            code: code.into(),
            message: message.into(),
        }
    }
}

/// 契约解析与校验错误。
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ContractError {
    #[error("JSON 语法错误: {0}")]
    JsonSyntax(String),
    #[error("契约校验失败，共 {} 项违规", .0.len())]
    ValidationFailed(Vec<ContractViolation>),
}

impl ContractError {
    pub fn violations(&self) -> &[ContractViolation] {
        match self {
            Self::JsonSyntax(_) => &[],
            Self::ValidationFailed(v) => v,
        }
    }
}

/// 协议版本协商结构（首版 major=1，允许次版本递增但拒绝未知主版本）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProtocolVersion {
    pub major: u32,
    #[serde(default)]
    pub minor: u32,
}

impl ProtocolVersion {
    pub const fn v1() -> Self {
        Self { major: 1, minor: 0 }
    }
}

/// 校验 JSON 对象中的 `protocol` 字段（支持整数 `1` 或对象 `{"major":1,"minor":0}`）。
fn validate_protocol_version_field(
    obj: &serde_json::Map<String, Value>,
    field_name: &str,
    expected_major: u32,
    violations: &mut Vec<ContractViolation>,
) {
    match obj.get(field_name) {
        None | Some(Value::Null) => {
            violations.push(ContractViolation::new(
                field_name,
                "REQUIRED_FIELD_MISSING",
                format!("缺少必填协议版本字段 `{field_name}`"),
            ));
        }
        Some(Value::Number(n)) => {
            if let Some(major) = n.as_u64() {
                if major != u64::from(expected_major) {
                    violations.push(ContractViolation::new(
                        field_name,
                        "UNSUPPORTED_PROTOCOL_MAJOR",
                        format!("不支持的协议主版本 {major}，当前仅支持主版本 {expected_major}"),
                    ));
                }
            } else {
                violations.push(ContractViolation::new(
                    field_name,
                    "INVALID_PROTOCOL_VERSION",
                    "协议版本必须为正整数或 {major, minor} 对象",
                ));
            }
        }
        Some(Value::Object(map)) => match map.get("major").and_then(Value::as_u64) {
            Some(major) if major == u64::from(expected_major) => {
                if let Some(minor) = map.get("minor") {
                    if minor.as_u64().is_none() {
                        violations.push(ContractViolation::new(
                            format!("{field_name}.minor"),
                            "INVALID_FIELD_TYPE",
                            "次版本 minor 必须为非负整数",
                        ));
                    }
                }
            }
            Some(major) => {
                violations.push(ContractViolation::new(
                    format!("{field_name}.major"),
                    "UNSUPPORTED_PROTOCOL_MAJOR",
                    format!("不支持的协议主版本 {major}，当前仅支持主版本 {expected_major}"),
                ));
            }
            None => {
                violations.push(ContractViolation::new(
                    format!("{field_name}.major"),
                    "REQUIRED_FIELD_MISSING",
                    "协议版本对象缺少合法的整数 major 字段",
                ));
            }
        },
        Some(_) => {
            violations.push(ContractViolation::new(
                field_name,
                "INVALID_FIELD_TYPE",
                "协议版本字段必须为整数或 {major, minor} 对象",
            ));
        }
    }
}

/// 标准化表示 `protocol` 字段（允许兼容反序列化整数 `1` 或 `{"major":1,"minor":0}`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NegotiatedVersion(pub ProtocolVersion);

impl Serialize for NegotiatedVersion {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for NegotiatedVersion {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        match value {
            Value::Number(n) => {
                let major = n
                    .as_u64()
                    .and_then(|v| u32::try_from(v).ok())
                    .ok_or_else(|| serde::de::Error::custom("协议主版本必须是合法 u32"))?;
                Ok(Self(ProtocolVersion { major, minor: 0 }))
            }
            Value::Object(_) => {
                let pv: ProtocolVersion =
                    serde_json::from_value(value).map_err(serde::de::Error::custom)?;
                Ok(Self(pv))
            }
            _ => Err(serde::de::Error::custom(
                "协议版本必须是整数或 {major, minor} 对象",
            )),
        }
    }
}

/// 外部导入器单次调用请求清单（`request.json`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdapterRequest {
    pub protocol: NegotiatedVersion,
    pub invocation_id: String,
    pub input_path: String,
    pub work_dir: String,
    pub seed_ref: String,
    pub output_dir: String,
    pub deadline_utc: String,
    pub profile_ref: String,
}

/// 字段规范类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldType {
    Text,
    Integer,
    Decimal,
    Boolean,
    Date,
    DateTime,
}

/// 记录中的单个强类型字段值。
///
/// 显式区分 `Null`、`Missing`、空文本 `Text("")` 与零 `Integer(0)` / `Decimal("0")`。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum TypedValue {
    Text(String),
    Integer(i64),
    /// 必须为规范十进制字符串（例如 `"125.00"`, `"-0.05"`），禁止使用浮点数。
    Decimal(String),
    Boolean(bool),
    Date(String),
    DateTime(String),
    Null,
    Missing,
}

/// 来源行坐标（指向本次候选输入表及可选的原表行号）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceRef {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sheet: Option<String>,
    /// 本次候选输入表的 1-based 逻辑数据行号。
    pub logical_row: u64,
    /// 本次候选输入表的 1-based 物理起始行号（含表头）。
    pub physical_start_row: u64,
    /// 本次候选输入表的 1-based 物理结束行号（跨行 CSV 时可大于起始行）。
    pub physical_end_row: u64,
    /// 对应原始输入表的 1-based 逻辑数据行号（可选）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin_row: Option<u64>,
}

/// `records.jsonl` 中的单条记录。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordLine {
    /// 快照内 1-based 顺序号，与 snapshot_id 组成联合主键。
    pub ordinal: u64,
    /// 规范字段名到类型化值的映射（使用 BTreeMap 保证序列化键序稳定）。
    pub fields: BTreeMap<String, TypedValue>,
    /// 可选来源行映射（一条输出可引用多行输入）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub source_refs: Vec<SourceRef>,
}

/// 快照来源类型：明确区分真实提交导入与外部已有导出。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SnapshotSourceKind {
    /// 通过受信任适配器执行并在事务提交后导出。
    CommittedImport,
    /// 直接从外部已有文件/结果表导入，提交状态未经验证。
    ExternalExport,
}

/// 导入执行状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InvocationStatus {
    Succeeded,
    Failed,
    TimedOut,
    Cancelled,
}

/// 提交确认状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommitStatus {
    Committed,
    NotCommitted,
    RolledBack,
    Unverified,
}

/// 完成清单中的字段定义。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldSchema {
    pub name: String,
    pub field_type: FieldType,
    #[serde(default)]
    pub nullable: bool,
}

/// 错误分类（不将外部原始标准输出写入共享报告）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCategory {
    InvalidInput,
    ProtocolMismatch,
    ExecutionFailed,
    NotCommitted,
    Timeout,
    Cancelled,
    InternalError,
}

/// 结构化诊断摘要。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdapterDiagnostics {
    pub category: ErrorCategory,
    pub message: String,
    pub retryable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truncated_detail: Option<String>,
}

/// 完成清单（`manifest.json`），必须在 `records.jsonl` 写完关闭后最后发布。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompletionManifest {
    pub protocol: NegotiatedVersion,
    pub source_kind: SnapshotSourceKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invocation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build_id: Option<String>,
    pub status: InvocationStatus,
    pub commit_status: CommitStatus,
    pub row_count: u64,
    pub fields: Vec<FieldSchema>,
    pub records_digest: String,
    #[serde(default = "default_records_file")]
    pub records_file: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnostics: Option<AdapterDiagnostics>,
}

fn default_records_file() -> String {
    "records.jsonl".to_string()
}

/// 应用层请求信封（CLI 与 Tauri 桌面共用）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EnvelopeRequest {
    pub protocol: NegotiatedVersion,
    pub request_id: String,
    pub operation: String,
    #[serde(default)]
    pub params: Value,
}

/// 应用层响应信封。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EnvelopeResponse {
    pub protocol: NegotiatedVersion,
    pub request_id: String,
    pub ok: bool,
    pub exit_code: crate::ExitCode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<AdapterDiagnostics>,
}

/// 异步运行事件阶段。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunEventKind {
    Started,
    PreflightDone,
    SideCompleted,
    DiffReady,
    CandidateEvaluated,
    BestUpdated,
    CancelRequested,
    Terminal,
}

/// 持久且单调递增的运行事件（CLI 事件模式 JSONL 与 Tauri Channel 共用）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunEvent {
    pub protocol: NegotiatedVersion,
    pub run_id: String,
    /// 运行内严格单调递增序号（>= 1），重复消费无副作用。
    pub seq: u64,
    pub stage: String,
    pub timestamp_utc: String,
    pub event: RunEventKind,
    #[serde(default)]
    pub payload: Value,
}

/// 严格校验十进制字符串格式：可选前导 `+/-`，至少一位数字，最多一个小数点，不含科学计数法或空白。
pub fn is_valid_decimal_string(s: &str) -> bool {
    if s.is_empty() {
        return false;
    }
    let body = s.strip_prefix(['+', '-']).unwrap_or(s);
    if body.is_empty() {
        return false;
    }
    let mut parts = body.split('.');
    let int_part = parts.next().unwrap_or("");
    let frac_part = parts.next();
    if parts.next().is_some() {
        return false;
    }
    if int_part.is_empty() || !int_part.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    if let Some(frac) = frac_part {
        if frac.is_empty() || !frac.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
    }
    true
}

/// 校验 `sha256:<64位小写hex>` 摘要格式。
pub fn is_valid_sha256_digest(s: &str) -> bool {
    match s.strip_prefix("sha256:") {
        Some(hex) => {
            hex.len() == 64
                && hex
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        }
        None => false,
    }
}

fn require_non_empty_string(
    obj: &serde_json::Map<String, Value>,
    field: &str,
    violations: &mut Vec<ContractViolation>,
) {
    match obj.get(field) {
        None | Some(Value::Null) => violations.push(ContractViolation::new(
            field,
            "REQUIRED_FIELD_MISSING",
            format!("缺少必填字段 `{field}`"),
        )),
        Some(Value::String(s)) if s.trim().is_empty() => violations.push(ContractViolation::new(
            field,
            "EMPTY_STRING",
            format!("字段 `{field}` 不能为空字符串"),
        )),
        Some(Value::String(_)) => {}
        Some(_) => violations.push(ContractViolation::new(
            field,
            "INVALID_FIELD_TYPE",
            format!("字段 `{field}` 必须为字符串"),
        )),
    }
}

/// 解析并领域校验外部导入器请求清单。
pub fn parse_and_validate_request(raw_json: &str) -> Result<AdapterRequest, ContractError> {
    let val: Value =
        serde_json::from_str(raw_json).map_err(|e| ContractError::JsonSyntax(e.to_string()))?;
    let obj = match val.as_object() {
        Some(o) => o,
        None => {
            return Err(ContractError::ValidationFailed(vec![
                ContractViolation::new("$", "INVALID_ROOT_TYPE", "请求清单根节点必须为 JSON 对象"),
            ]));
        }
    };

    let mut violations = Vec::new();
    validate_protocol_version_field(obj, "protocol", ADAPTER_PROTOCOL_VERSION, &mut violations);
    for field in [
        "invocation_id",
        "input_path",
        "work_dir",
        "seed_ref",
        "output_dir",
        "deadline_utc",
        "profile_ref",
    ] {
        require_non_empty_string(obj, field, &mut violations);
    }

    if !violations.is_empty() {
        return Err(ContractError::ValidationFailed(violations));
    }

    serde_json::from_value(val).map_err(|e| {
        ContractError::ValidationFailed(vec![ContractViolation::new(
            "$",
            "DESERIALIZE_ERROR",
            e.to_string(),
        )])
    })
}

/// 解析并领域校验 `records.jsonl` 的单行记录。
///
/// 关键约束：若 `decimal` 字段传入了 JSON 浮点数或数字，而非十进制字符串，精确报错到 `fields.<name>.value`。
pub fn parse_and_validate_record_line(raw_json: &str) -> Result<RecordLine, ContractError> {
    let val: Value =
        serde_json::from_str(raw_json).map_err(|e| ContractError::JsonSyntax(e.to_string()))?;
    let obj = match val.as_object() {
        Some(o) => o,
        None => {
            return Err(ContractError::ValidationFailed(vec![
                ContractViolation::new("$", "INVALID_ROOT_TYPE", "记录行必须为 JSON 对象"),
            ]));
        }
    };

    let mut violations = Vec::new();
    match obj.get("ordinal") {
        None | Some(Value::Null) => violations.push(ContractViolation::new(
            "ordinal",
            "REQUIRED_FIELD_MISSING",
            "缺少必填序号字段 `ordinal`",
        )),
        Some(Value::Number(n)) => match n.as_u64() {
            Some(v) if v >= 1 => {}
            _ => violations.push(ContractViolation::new(
                "ordinal",
                "INVALID_ORDINAL",
                "记录序号 ordinal 必须为 >= 1 的整数",
            )),
        },
        Some(_) => violations.push(ContractViolation::new(
            "ordinal",
            "INVALID_FIELD_TYPE",
            "记录序号 ordinal 必须为整数",
        )),
    }

    match obj.get("fields") {
        None | Some(Value::Null) => violations.push(ContractViolation::new(
            "fields",
            "REQUIRED_FIELD_MISSING",
            "缺少必填字段映射 `fields`",
        )),
        Some(Value::Object(fields_map)) => {
            for (field_name, field_val) in fields_map {
                let base_path = format!("fields.{field_name}");
                let Some(typed_obj) = field_val.as_object() else {
                    violations.push(ContractViolation::new(
                        base_path,
                        "INVALID_TYPED_VALUE",
                        "字段值必须为带 type 的结构化对象",
                    ));
                    continue;
                };
                let Some(type_str) = typed_obj.get("type").and_then(Value::as_str) else {
                    violations.push(ContractViolation::new(
                        format!("{base_path}.type"),
                        "REQUIRED_FIELD_MISSING",
                        "字段值缺少字符串类型的 `type`",
                    ));
                    continue;
                };
                match type_str {
                    "text" | "date" | "date_time" => {
                        if !matches!(typed_obj.get("value"), Some(Value::String(_))) {
                            violations.push(ContractViolation::new(
                                format!("{base_path}.value"),
                                "INVALID_FIELD_TYPE",
                                format!("类型 `{type_str}` 的 value 必须为字符串"),
                            ));
                        }
                    }
                    "integer" => {
                        if typed_obj.get("value").and_then(Value::as_i64).is_none() {
                            violations.push(ContractViolation::new(
                                format!("{base_path}.value"),
                                "INVALID_INTEGER_VALUE",
                                "类型 `integer` 的 value 必须为 64 位有符号整数",
                            ));
                        }
                    }
                    "decimal" => match typed_obj.get("value") {
                        Some(Value::String(s)) => {
                            if !is_valid_decimal_string(s) {
                                violations.push(ContractViolation::new(
                                    format!("{base_path}.value"),
                                    "INVALID_DECIMAL_STRING",
                                    format!("非法十进制字符串 `{s}`"),
                                ));
                            }
                        }
                        Some(Value::Number(_)) => {
                            violations.push(ContractViolation::new(
                                format!("{base_path}.value"),
                                "DECIMAL_MUST_BE_STRING",
                                "十进制金额禁止使用 JSON 数值或浮点数，必须使用十进制字符串",
                            ));
                        }
                        _ => {
                            violations.push(ContractViolation::new(
                                format!("{base_path}.value"),
                                "INVALID_FIELD_TYPE",
                                "类型 `decimal` 的 value 必须为十进制字符串",
                            ));
                        }
                    },
                    "boolean" => {
                        if !matches!(typed_obj.get("value"), Some(Value::Bool(_))) {
                            violations.push(ContractViolation::new(
                                format!("{base_path}.value"),
                                "INVALID_FIELD_TYPE",
                                "类型 `boolean` 的 value 必须为布尔值",
                            ));
                        }
                    }
                    "null" | "missing" => {
                        if let Some(v) = typed_obj.get("value") {
                            if !v.is_null() {
                                violations.push(ContractViolation::new(
                                    format!("{base_path}.value"),
                                    "UNEXPECTED_VALUE",
                                    format!("类型 `{type_str}` 不应携带非空 value"),
                                ));
                            }
                        }
                    }
                    other => {
                        violations.push(ContractViolation::new(
                            format!("{base_path}.type"),
                            "UNSUPPORTED_VALUE_TYPE",
                            format!("未知字段值类型 `{other}`"),
                        ));
                    }
                }
            }
        }
        Some(_) => violations.push(ContractViolation::new(
            "fields",
            "INVALID_FIELD_TYPE",
            "字段映射 `fields` 必须为 JSON 对象",
        )),
    }

    if let Some(refs_val) = obj.get("source_refs") {
        match refs_val.as_array() {
            Some(arr) => {
                for (idx, item) in arr.iter().enumerate() {
                    let prefix = format!("source_refs[{idx}]");
                    let Some(ro) = item.as_object() else {
                        violations.push(ContractViolation::new(
                            prefix,
                            "INVALID_FIELD_TYPE",
                            "source_refs 元素必须为对象",
                        ));
                        continue;
                    };
                    let logical = ro.get("logical_row").and_then(Value::as_u64);
                    let start = ro.get("physical_start_row").and_then(Value::as_u64);
                    let end = ro.get("physical_end_row").and_then(Value::as_u64);
                    if !matches!(logical, Some(v) if v >= 1) {
                        violations.push(ContractViolation::new(
                            format!("{prefix}.logical_row"),
                            "INVALID_ROW_NUMBER",
                            "logical_row 必须为 >= 1 的整数",
                        ));
                    }
                    if !matches!(start, Some(v) if v >= 1) {
                        violations.push(ContractViolation::new(
                            format!("{prefix}.physical_start_row"),
                            "INVALID_ROW_NUMBER",
                            "physical_start_row 必须为 >= 1 的整数",
                        ));
                    }
                    if !matches!(end, Some(v) if v >= 1) {
                        violations.push(ContractViolation::new(
                            format!("{prefix}.physical_end_row"),
                            "INVALID_ROW_NUMBER",
                            "physical_end_row 必须为 >= 1 的整数",
                        ));
                    }
                    if let (Some(s), Some(e)) = (start, end) {
                        if e < s {
                            violations.push(ContractViolation::new(
                                format!("{prefix}.physical_end_row"),
                                "INVALID_ROW_RANGE",
                                "physical_end_row 不得小于 physical_start_row",
                            ));
                        }
                    }
                    if let Some(orig) = ro.get("origin_row") {
                        if !orig.is_null() && !matches!(orig.as_u64(), Some(v) if v >= 1) {
                            violations.push(ContractViolation::new(
                                format!("{prefix}.origin_row"),
                                "INVALID_ROW_NUMBER",
                                "origin_row 若提供则必须为 >= 1 的整数",
                            ));
                        }
                    }
                }
            }
            None => violations.push(ContractViolation::new(
                "source_refs",
                "INVALID_FIELD_TYPE",
                "source_refs 必须为数组",
            )),
        }
    }

    if !violations.is_empty() {
        return Err(ContractError::ValidationFailed(violations));
    }

    serde_json::from_value(val).map_err(|e| {
        ContractError::ValidationFailed(vec![ContractViolation::new(
            "$",
            "DESERIALIZE_ERROR",
            e.to_string(),
        )])
    })
}

/// 解析并领域校验完成清单（`manifest.json`）。
pub fn parse_and_validate_manifest(raw_json: &str) -> Result<CompletionManifest, ContractError> {
    let val: Value =
        serde_json::from_str(raw_json).map_err(|e| ContractError::JsonSyntax(e.to_string()))?;
    let obj = match val.as_object() {
        Some(o) => o,
        None => {
            return Err(ContractError::ValidationFailed(vec![
                ContractViolation::new("$", "INVALID_ROOT_TYPE", "完成清单根节点必须为 JSON 对象"),
            ]));
        }
    };

    let mut violations = Vec::new();
    validate_protocol_version_field(obj, "protocol", ADAPTER_PROTOCOL_VERSION, &mut violations);

    let source_kind = obj.get("source_kind").and_then(Value::as_str);
    match source_kind {
        Some("committed_import") => {
            require_non_empty_string(obj, "invocation_id", &mut violations);
            require_non_empty_string(obj, "build_id", &mut violations);
        }
        Some("external_export") => {
            // 外部导出不得伪造已提交事务
            if obj.get("commit_status").and_then(Value::as_str) == Some("committed") {
                violations.push(ContractViolation::new(
                    "commit_status",
                    "EXTERNAL_EXPORT_CANNOT_CLAIM_COMMITTED",
                    "外部导出快照禁止声明 commit_status=committed，必须标注为 unverified",
                ));
            }
        }
        None => violations.push(ContractViolation::new(
            "source_kind",
            "REQUIRED_FIELD_MISSING",
            "缺少必填来源类型 `source_kind`（committed_import 或 external_export）",
        )),
        Some(other) => violations.push(ContractViolation::new(
            "source_kind",
            "INVALID_ENUM_VALUE",
            format!("未知 source_kind `{other}`"),
        )),
    }

    let status = obj.get("status").and_then(Value::as_str);
    if !matches!(
        status,
        Some("succeeded" | "failed" | "timed_out" | "cancelled")
    ) {
        violations.push(ContractViolation::new(
            "status",
            "INVALID_STATUS",
            "缺少或非法的执行状态 `status`",
        ));
    }

    let commit_status = obj.get("commit_status").and_then(Value::as_str);
    if !matches!(
        commit_status,
        Some("committed" | "not_committed" | "rolled_back" | "unverified")
    ) {
        violations.push(ContractViolation::new(
            "commit_status",
            "INVALID_COMMIT_STATUS",
            "缺少或非法的提交状态 `commit_status`",
        ));
    }

    if obj.get("row_count").and_then(Value::as_u64).is_none() {
        violations.push(ContractViolation::new(
            "row_count",
            "INVALID_ROW_COUNT",
            "缺少或非法的非负整数 `row_count`",
        ));
    }

    match obj.get("records_digest").and_then(Value::as_str) {
        Some(d) if is_valid_sha256_digest(d) => {}
        Some(_) => violations.push(ContractViolation::new(
            "records_digest",
            "INVALID_DIGEST_FORMAT",
            "records_digest 必须符合 sha256:<64位小写hex> 格式",
        )),
        None => violations.push(ContractViolation::new(
            "records_digest",
            "REQUIRED_FIELD_MISSING",
            "缺少必填字段 `records_digest`",
        )),
    }

    match obj.get("fields").and_then(Value::as_array) {
        Some(arr) if !arr.is_empty() => {
            let mut seen = BTreeSet::new();
            for (idx, item) in arr.iter().enumerate() {
                let prefix = format!("fields[{idx}]");
                let Some(fo) = item.as_object() else {
                    violations.push(ContractViolation::new(
                        prefix,
                        "INVALID_FIELD_TYPE",
                        "字段定义元素必须为对象",
                    ));
                    continue;
                };
                match fo.get("name").and_then(Value::as_str) {
                    Some(name) if !name.trim().is_empty() => {
                        if !seen.insert(name.to_string()) {
                            violations.push(ContractViolation::new(
                                format!("{prefix}.name"),
                                "DUPLICATE_FIELD_NAME",
                                format!("字段定义中存在重复列名 `{name}`"),
                            ));
                        }
                    }
                    _ => violations.push(ContractViolation::new(
                        format!("{prefix}.name"),
                        "REQUIRED_FIELD_MISSING",
                        "字段定义缺少非空 name",
                    )),
                }
                let valid_type = matches!(
                    fo.get("field_type").and_then(Value::as_str),
                    Some("text" | "integer" | "decimal" | "boolean" | "date" | "date_time")
                );
                if !valid_type {
                    violations.push(ContractViolation::new(
                        format!("{prefix}.field_type"),
                        "INVALID_FIELD_TYPE",
                        "字段定义缺少合法的 field_type",
                    ));
                }
            }
        }
        Some(_) => violations.push(ContractViolation::new(
            "fields",
            "EMPTY_FIELDS",
            "完成清单必须包含至少一个字段定义（空表也应保留表头定义）",
        )),
        None => violations.push(ContractViolation::new(
            "fields",
            "REQUIRED_FIELD_MISSING",
            "缺少必填字段定义数组 `fields`",
        )),
    }

    if !violations.is_empty() {
        return Err(ContractError::ValidationFailed(violations));
    }

    serde_json::from_value(val).map_err(|e| {
        ContractError::ValidationFailed(vec![ContractViolation::new(
            "$",
            "DESERIALIZE_ERROR",
            e.to_string(),
        )])
    })
}

/// 解析并校验运行事件对象。
pub fn parse_and_validate_event(raw_json: &str) -> Result<RunEvent, ContractError> {
    let val: Value =
        serde_json::from_str(raw_json).map_err(|e| ContractError::JsonSyntax(e.to_string()))?;
    let obj = match val.as_object() {
        Some(o) => o,
        None => {
            return Err(ContractError::ValidationFailed(vec![
                ContractViolation::new("$", "INVALID_ROOT_TYPE", "事件根节点必须为 JSON 对象"),
            ]));
        }
    };

    let mut violations = Vec::new();
    validate_protocol_version_field(obj, "protocol", PROJECT_PROTOCOL_VERSION, &mut violations);
    require_non_empty_string(obj, "run_id", &mut violations);
    require_non_empty_string(obj, "stage", &mut violations);
    require_non_empty_string(obj, "timestamp_utc", &mut violations);

    match obj.get("seq").and_then(Value::as_u64) {
        Some(seq) if seq >= 1 => {}
        _ => violations.push(ContractViolation::new(
            "seq",
            "INVALID_EVENT_SEQ",
            "事件序号 seq 必须为 >= 1 的整数",
        )),
    }

    if !violations.is_empty() {
        return Err(ContractError::ValidationFailed(violations));
    }

    serde_json::from_value(val).map_err(|e| {
        ContractError::ValidationFailed(vec![ContractViolation::new(
            "event",
            "DESERIALIZE_ERROR",
            e.to_string(),
        )])
    })
}

/// 判断一个已通过契约解析的完成清单是否可作为有效快照进入比较。
pub fn manifest_is_acceptable_for_compare(manifest: &CompletionManifest) -> Result<(), String> {
    if manifest.status != InvocationStatus::Succeeded {
        return Err(format!(
            "导入未成功（status={:?}），禁止生成有效快照",
            manifest.status
        ));
    }
    match manifest.source_kind {
        SnapshotSourceKind::CommittedImport => {
            if manifest.commit_status != CommitStatus::Committed {
                return Err(format!(
                    "真实导入未确认提交（commit_status={:?}），拒绝生成有效快照",
                    manifest.commit_status
                ));
            }
        }
        SnapshotSourceKind::ExternalExport => {
            if manifest.commit_status != CommitStatus::Unverified {
                return Err(format!(
                    "外部导出快照必须标注 commit_status=unverified，实际为 {:?}",
                    manifest.commit_status
                ));
            }
        }
    }
    Ok(())
}
