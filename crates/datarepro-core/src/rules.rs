//! 声明式业务规则与比较契约编译器（D1-11，覆盖 F04-T03）。

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::contract::{is_valid_decimal_string, ContractViolation, FieldType};

/// 文本规范化选项（默认全部关闭，保持原样比较）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextNormalization {
    #[serde(default)]
    pub trim_whitespace: bool,
    #[serde(default)]
    pub ascii_case_fold: bool,
    #[serde(default)]
    pub unicode_nfc: bool,
}

/// 十进制舍入模式。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoundingMode {
    #[default]
    HalfUp,
    HalfEven,
    Truncate,
}

/// 十进制精度与容差配置（所有容差均用十进制字符串表示）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DecimalSpec {
    pub scale: u32,
    #[serde(default)]
    pub rounding: RoundingMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub abs_tolerance: Option<String>,
}

/// 单个规范字段的类型与比较口径。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldRuleSpec {
    pub canonical_name: String,
    pub field_type: FieldType,
    #[serde(default)]
    pub text_norm: TextNormalization,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decimal: Option<DecimalSpec>,
    /// 日期/时间类型必填显式格式（例如 `"%Y-%m-%d"`），严禁依据本机区域自动猜测。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date_format: Option<String>,
    #[serde(default)]
    pub null_markers: Vec<String>,
}

/// 显式声明的忽略字段规则。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IgnoredFieldRule {
    pub field: String,
    pub reason: String,
}

/// 允许变化的精确范围与审批理由（不能全局压掉缺失或修改业务键）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AllowedChangeRule {
    pub rule_id: String,
    pub field: String,
    pub reason: String,
    pub revision: u32,
    /// 可选限定到特定规范键前缀或精确键；为空表示仅匹配该字段的修改项。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_scope: Option<String>,
}

/// 独立业务断言严重等级。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssertionSeverity {
    Blocking,
    Warning,
}

/// 预定义独立业务断言类别（对齐 F04）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BusinessAssertionKind {
    Required {
        field: String,
    },
    Unique {
        fields: Vec<String>,
    },
    Range {
        field: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max: Option<String>,
    },
    EnumValues {
        field: String,
        allowed: Vec<String>,
    },
    QtyTimesPriceEqualsAmount {
        qty_field: String,
        unit_price_field: String,
        amount_field: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tolerance: Option<String>,
    },
}

/// 独立业务检查定义（分别作用于 A、B 或 C，不以 A 为绝对真值）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BusinessAssertionSpec {
    pub rule_id: String,
    pub severity: AssertionSeverity,
    pub check: BusinessAssertionKind,
}

/// 声明式比较契约（分开保存输入映射、左/右输出映射、键、类型、忽略、允许变化与独立断言）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompareContract {
    pub protocol: u32,
    /// 原始输入表列名 → 规范名（可选，供双导入与来源追踪使用）。
    #[serde(default)]
    pub input_mapping: BTreeMap<String, String>,
    /// 基准侧（A / Left）输出列名 → 规范名。
    pub left_mapping: BTreeMap<String, String>,
    /// 待测侧（B / Right / C）输出列名 → 规范名。
    pub right_mapping: BTreeMap<String, String>,
    pub fields: Vec<FieldRuleSpec>,
    pub business_keys: Vec<String>,
    #[serde(default)]
    pub ignored_fields: Vec<IgnoredFieldRule>,
    #[serde(default)]
    pub allowed_changes: Vec<AllowedChangeRule>,
    #[serde(default)]
    pub assertions: Vec<BusinessAssertionSpec>,
    /// 受保护的已选定约简目标依赖字段（不允许通过忽略规则使目标失效）。
    #[serde(default)]
    pub protected_target_fields: Vec<String>,
}

/// 通过领域编译检查后的可执行声明式比较计划。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompiledContract {
    pub contract: CompareContract,
    pub field_index: BTreeMap<String, FieldRuleSpec>,
    pub ignored_set: BTreeSet<String>,
    pub key_set: BTreeSet<String>,
    /// 确定性规范化 JSON（往返序列化前后逐字节稳定，可用于摘要对比）。
    pub canonical_json: String,
}

/// 编译并严格验证声明式比较契约，所有冲突均精确定位到配置字段路径。
pub fn compile_contract(
    contract: &CompareContract,
) -> Result<CompiledContract, Vec<ContractViolation>> {
    let mut violations = Vec::new();

    if contract.protocol != 1 {
        violations.push(ContractViolation::new(
            "protocol",
            "UNSUPPORTED_CONTRACT_PROTOCOL",
            format!(
                "不支持的比较契约协议版本 {}，当前仅支持 1",
                contract.protocol
            ),
        ));
    }

    // 1. 校验字段定义：非空、无重名、日期格式与十进制参数合法
    let mut field_index: BTreeMap<String, FieldRuleSpec> = BTreeMap::new();
    if contract.fields.is_empty() {
        violations.push(ContractViolation::new(
            "fields",
            "EMPTY_FIELDS",
            "比较契约必须至少声明一个规范字段",
        ));
    }

    for (idx, f) in contract.fields.iter().enumerate() {
        let prefix = format!("fields[{idx}]");
        if f.canonical_name.trim().is_empty() {
            violations.push(ContractViolation::new(
                format!("{prefix}.canonical_name"),
                "EMPTY_FIELD_NAME",
                "规范字段名不能为空",
            ));
            continue;
        }
        if field_index.contains_key(&f.canonical_name) {
            violations.push(ContractViolation::new(
                format!("{prefix}.canonical_name"),
                "DUPLICATE_CANONICAL_FIELD",
                format!("规范字段 `{}` 重复声明", f.canonical_name),
            ));
            continue;
        }
        if matches!(f.field_type, FieldType::Date | FieldType::DateTime) {
            let fmt_ok = f
                .date_format
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty());
            if !fmt_ok {
                violations.push(ContractViolation::new(
                    format!("{prefix}.date_format"),
                    "MISSING_DATE_FORMAT",
                    format!(
                        "日期/时间字段 `{}` 必须显式声明 date_format，禁止按本机区域猜测",
                        f.canonical_name
                    ),
                ));
            }
        }
        if let Some(ref dec) = f.decimal {
            if let Some(ref tol) = dec.abs_tolerance {
                if !is_valid_decimal_string(tol) || tol.starts_with('-') {
                    violations.push(ContractViolation::new(
                        format!("{prefix}.decimal.abs_tolerance"),
                        "INVALID_TOLERANCE",
                        format!("十进制容差 `{tol}` 必须为非负合法十进制字符串"),
                    ));
                }
            }
        }
        field_index.insert(f.canonical_name.clone(), f.clone());
    }

    // 2. 校验映射表：目标规范名必须已声明，且同一映射表不得出现多源列指向同一规范名
    validate_mapping_table(
        "input_mapping",
        &contract.input_mapping,
        &field_index,
        &mut violations,
    );
    let left_targets = validate_mapping_table(
        "left_mapping",
        &contract.left_mapping,
        &field_index,
        &mut violations,
    );
    let right_targets = validate_mapping_table(
        "right_mapping",
        &contract.right_mapping,
        &field_index,
        &mut violations,
    );

    // 3. 校验业务键：非空、无重复、左右均有映射、不允许使用容差
    let mut key_set = BTreeSet::new();
    if contract.business_keys.is_empty() {
        violations.push(ContractViolation::new(
            "business_keys",
            "EMPTY_BUSINESS_KEYS",
            "必须至少指定一个业务键字段",
        ));
    }
    for (idx, k) in contract.business_keys.iter().enumerate() {
        let path = format!("business_keys[{idx}]");
        if !key_set.insert(k.clone()) {
            violations.push(ContractViolation::new(
                path.clone(),
                "DUPLICATE_BUSINESS_KEY",
                format!("业务键字段 `{k}` 重复声明"),
            ));
            continue;
        }
        if !field_index.contains_key(k) {
            violations.push(ContractViolation::new(
                path.clone(),
                "UNKNOWN_KEY_FIELD",
                format!("业务键字段 `{k}` 未在 fields 中声明"),
            ));
            continue;
        }
        if !left_targets.contains(k) {
            violations.push(ContractViolation::new(
                path.clone(),
                "KEY_MISSING_IN_LEFT_MAPPING",
                format!("业务键字段 `{k}` 缺少左侧输出映射"),
            ));
        }
        if !right_targets.contains(k) {
            violations.push(ContractViolation::new(
                path.clone(),
                "KEY_MISSING_IN_RIGHT_MAPPING",
                format!("业务键字段 `{k}` 缺少右侧输出映射"),
            ));
        }
        if let Some(f) = field_index.get(k) {
            if f.decimal
                .as_ref()
                .and_then(|d| d.abs_tolerance.as_ref())
                .is_some()
            {
                let f_idx = contract
                    .fields
                    .iter()
                    .position(|item| item.canonical_name == *k)
                    .unwrap_or(0);
                violations.push(ContractViolation::new(
                    format!("fields[{f_idx}].decimal.abs_tolerance"),
                    "BUSINESS_KEY_TOLERANCE_FORBIDDEN",
                    format!("业务键字段 `{k}` 禁止使用容差或模糊匹配"),
                ));
            }
        }
    }

    // 4. 校验忽略字段：禁止忽略业务键（F04-T03）或受保护的约简目标字段
    let protected_set: BTreeSet<&str> = contract
        .protected_target_fields
        .iter()
        .map(String::as_str)
        .collect();
    let mut ignored_set = BTreeSet::new();
    for (idx, ig) in contract.ignored_fields.iter().enumerate() {
        let prefix = format!("ignored_fields[{idx}]");
        if !field_index.contains_key(&ig.field) {
            violations.push(ContractViolation::new(
                format!("{prefix}.field"),
                "UNKNOWN_IGNORED_FIELD",
                format!("忽略字段 `{}` 未在 fields 中声明", ig.field),
            ));
            continue;
        }
        if key_set.contains(&ig.field) {
            violations.push(ContractViolation::new(
                format!("{prefix}.field"),
                "IGNORE_BUSINESS_KEY_FORBIDDEN",
                format!("禁止忽略业务键字段 `{}`", ig.field),
            ));
            continue;
        }
        if protected_set.contains(ig.field.as_str()) {
            violations.push(ContractViolation::new(
                format!("{prefix}.field"),
                "IGNORE_TARGET_FIELD_FORBIDDEN",
                format!("禁止忽略受保护的约简目标字段 `{}`", ig.field),
            ));
            continue;
        }
        if ig.reason.trim().is_empty() {
            violations.push(ContractViolation::new(
                format!("{prefix}.reason"),
                "EMPTY_IGNORE_REASON",
                format!("忽略字段 `{}` 必须填写原因", ig.field),
            ));
        }
        ignored_set.insert(ig.field.clone());
    }

    // 5. 校验允许变化规则
    let mut allowed_ids = BTreeSet::new();
    for (idx, ac) in contract.allowed_changes.iter().enumerate() {
        let prefix = format!("allowed_changes[{idx}]");
        if ac.rule_id.trim().is_empty() || !allowed_ids.insert(ac.rule_id.clone()) {
            violations.push(ContractViolation::new(
                format!("{prefix}.rule_id"),
                "INVALID_OR_DUPLICATE_RULE_ID",
                "允许变化规则 rule_id 必须非空且唯一",
            ));
        }
        if !field_index.contains_key(&ac.field) {
            violations.push(ContractViolation::new(
                format!("{prefix}.field"),
                "UNKNOWN_ALLOWED_CHANGE_FIELD",
                format!("允许变化字段 `{}` 未在 fields 中声明", ac.field),
            ));
        } else if key_set.contains(&ac.field) {
            violations.push(ContractViolation::new(
                format!("{prefix}.field"),
                "ALLOWED_CHANGE_ON_KEY_FORBIDDEN",
                format!("业务键字段 `{}` 不允许配置为允许变更", ac.field),
            ));
        }
        if ac.reason.trim().is_empty() {
            violations.push(ContractViolation::new(
                format!("{prefix}.reason"),
                "EMPTY_REASON",
                "允许变化规则必须填写审批理由",
            ));
        }
    }

    // 6. 校验独立业务断言依赖
    let mut assertion_ids = BTreeSet::new();
    for (idx, a) in contract.assertions.iter().enumerate() {
        let prefix = format!("assertions[{idx}]");
        if a.rule_id.trim().is_empty() || !assertion_ids.insert(a.rule_id.clone()) {
            violations.push(ContractViolation::new(
                format!("{prefix}.rule_id"),
                "INVALID_OR_DUPLICATE_RULE_ID",
                "独立断言 rule_id 必须非空且唯一",
            ));
        }
        match &a.check {
            BusinessAssertionKind::Required { field } => {
                check_field_exists(
                    &format!("{prefix}.check.field"),
                    field,
                    &field_index,
                    &mut violations,
                );
            }
            BusinessAssertionKind::Unique { fields } => {
                if fields.is_empty() {
                    violations.push(ContractViolation::new(
                        format!("{prefix}.check.fields"),
                        "EMPTY_UNIQUE_FIELDS",
                        "唯一性断言至少包含一个字段",
                    ));
                }
                for (fi, f) in fields.iter().enumerate() {
                    check_field_exists(
                        &format!("{prefix}.check.fields[{fi}]"),
                        f,
                        &field_index,
                        &mut violations,
                    );
                }
            }
            BusinessAssertionKind::Range { field, min, max } => {
                check_field_exists(
                    &format!("{prefix}.check.field"),
                    field,
                    &field_index,
                    &mut violations,
                );
                if min.is_none() && max.is_none() {
                    violations.push(ContractViolation::new(
                        format!("{prefix}.check"),
                        "EMPTY_RANGE_BOUNDS",
                        "区间断言必须至少提供 min 或 max",
                    ));
                }
                if let Some(m) = min {
                    if !is_valid_decimal_string(m) {
                        violations.push(ContractViolation::new(
                            format!("{prefix}.check.min"),
                            "INVALID_BOUND_NUMBER",
                            format!("区间下界 `{m}` 必须为合法十进制字符串"),
                        ));
                    }
                }
                if let Some(m) = max {
                    if !is_valid_decimal_string(m) {
                        violations.push(ContractViolation::new(
                            format!("{prefix}.check.max"),
                            "INVALID_BOUND_NUMBER",
                            format!("区间上界 `{m}` 必须为合法十进制字符串"),
                        ));
                    }
                }
            }
            BusinessAssertionKind::EnumValues { field, allowed } => {
                check_field_exists(
                    &format!("{prefix}.check.field"),
                    field,
                    &field_index,
                    &mut violations,
                );
                if allowed.is_empty() {
                    violations.push(ContractViolation::new(
                        format!("{prefix}.check.allowed"),
                        "EMPTY_ENUM_VALUES",
                        "枚举断言必须至少包含一个允许值",
                    ));
                }
            }
            BusinessAssertionKind::QtyTimesPriceEqualsAmount {
                qty_field,
                unit_price_field,
                amount_field,
                tolerance,
            } => {
                check_field_exists(
                    &format!("{prefix}.check.qty_field"),
                    qty_field,
                    &field_index,
                    &mut violations,
                );
                check_field_exists(
                    &format!("{prefix}.check.unit_price_field"),
                    unit_price_field,
                    &field_index,
                    &mut violations,
                );
                check_field_exists(
                    &format!("{prefix}.check.amount_field"),
                    amount_field,
                    &field_index,
                    &mut violations,
                );
                if let Some(tol) = tolerance {
                    if !is_valid_decimal_string(tol) || tol.starts_with('-') {
                        violations.push(ContractViolation::new(
                            format!("{prefix}.check.tolerance"),
                            "INVALID_TOLERANCE",
                            format!("乘积校验容差 `{tol}` 必须为非负合法十进制字符串"),
                        ));
                    }
                }
            }
        }
    }

    if !violations.is_empty() {
        return Err(violations);
    }

    // 生成规范化有序版本（字段按规范名排序，忽略与允许项按字段/ID 排序）确保往返摘要恒定
    let mut normalized = contract.clone();
    normalized
        .fields
        .sort_by(|a, b| a.canonical_name.cmp(&b.canonical_name));
    normalized
        .ignored_fields
        .sort_by(|a, b| a.field.cmp(&b.field));
    normalized
        .allowed_changes
        .sort_by(|a, b| a.rule_id.cmp(&b.rule_id));
    normalized
        .assertions
        .sort_by(|a, b| a.rule_id.cmp(&b.rule_id));
    normalized.protected_target_fields.sort();

    let canonical_json = serde_json::to_string(&normalized).map_err(|e| {
        vec![ContractViolation::new(
            "$",
            "CANONICAL_SERIALIZE_ERROR",
            e.to_string(),
        )]
    })?;

    Ok(CompiledContract {
        contract: normalized,
        field_index,
        ignored_set,
        key_set,
        canonical_json,
    })
}

fn validate_mapping_table(
    table_name: &str,
    mapping: &BTreeMap<String, String>,
    field_index: &BTreeMap<String, FieldRuleSpec>,
    violations: &mut Vec<ContractViolation>,
) -> BTreeSet<String> {
    let mut seen_targets = BTreeMap::<String, String>::new();
    for (src_col, canonical) in mapping {
        let path = format!("{table_name}.{src_col}");
        if src_col.trim().is_empty() {
            violations.push(ContractViolation::new(
                path,
                "EMPTY_SOURCE_COLUMN",
                "源列名不能为空",
            ));
            continue;
        }
        if !field_index.contains_key(canonical) {
            violations.push(ContractViolation::new(
                path,
                "UNKNOWN_MAPPING_TARGET",
                format!("映射目标规范名 `{canonical}` 未在 fields 中声明"),
            ));
            continue;
        }
        if let Some(prev_src) = seen_targets.insert(canonical.clone(), src_col.clone()) {
            violations.push(ContractViolation::new(
                path,
                "DUPLICATE_MAPPING_TARGET",
                format!(
                    "映射表 `{table_name}` 中 `{prev_src}` 与 `{src_col}` 重复映射到同一规范字段 `{canonical}`"
                ),
            ));
        }
    }
    seen_targets.into_keys().collect()
}

fn check_field_exists(
    path: &str,
    field: &str,
    field_index: &BTreeMap<String, FieldRuleSpec>,
    violations: &mut Vec<ContractViolation>,
) {
    if !field_index.contains_key(field) {
        violations.push(ContractViolation::new(
            path,
            "UNKNOWN_ASSERTION_FIELD",
            format!("断言引用的字段 `{field}` 未在 fields 中声明"),
        ));
    }
}
