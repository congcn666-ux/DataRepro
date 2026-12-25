//! D7-01：确定可替换字段与依赖保护（F12，覆盖 F12-T02）。
//!
//! 从比较契约（规则、键、断言、允许变化）、冻结目标与模板依赖中推导每列的可替换性。
//! 业务键、目标字段、规则间接依赖、模板依赖与未知列默认受保护并禁止替换；
//! 仅允许用户明确选择属于 `Replaceable` 的列，并预演副本中仍会保留的敏感类别。

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::contract::FieldType;
use crate::rules::{BusinessAssertionKind, CompareContract};
use crate::target::FrozenTarget;

/// 列保护分类。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColumnProtectionClass {
    /// 非关键列，可由用户明确选择替换。
    Replaceable,
    /// 受规则、键、目标或模板保护，禁止替换。
    Protected,
    /// 输入中存在但未在规则映射中声明的列，因依赖不明禁止替换。
    Unknown,
}

/// 依赖保护来源。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DependencyKind {
    BusinessKey,
    TargetField,
    ProtectedTargetField,
    AssertionDependency,
    AllowedChangeDependency,
    TemplateDependency,
    UnknownColumn,
}

/// 单条依赖证据与影响说明。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColumnDependency {
    pub kind: DependencyKind,
    pub detail: String,
}

/// 副本中可能残留的敏感类别（用于人工复核，不宣称已完全匿名）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SensitiveCategory {
    BusinessIdentifier,
    TargetValue,
    RuleDependentData,
    UnselectedTextOrMetadata,
    UnknownUnmappedColumn,
}

impl SensitiveCategory {
    pub fn label(self) -> &'static str {
        match self {
            Self::BusinessIdentifier => "业务键原值（用于对齐和复现，未替换）",
            Self::TargetValue => "目标差异字段原值（用于复现判定，未替换）",
            Self::RuleDependentData => "规则或模板依赖字段（参与断言/容差/预期，未替换）",
            Self::UnselectedTextOrMetadata => "未选中的可替换文本/描述/元数据列",
            Self::UnknownUnmappedColumn => "未映射的未知列（依赖不明，保持原样）",
        }
    }
}

/// 模板或案例正向预期声明的附加依赖。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemplateDependencySpec {
    pub template_name: String,
    #[serde(default)]
    pub required_canonical_fields: Vec<String>,
    #[serde(default)]
    pub required_input_columns: Vec<String>,
}

/// 单个输入列的保护评估结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FieldPolicyEntry {
    pub input_column: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canonical_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_type: Option<FieldType>,
    pub classification: ColumnProtectionClass,
    pub dependencies: Vec<ColumnDependency>,
    pub sensitive_category: SensitiveCategory,
    pub impact_explanation: String,
}

/// 整表的可替换策略分析结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SanitizePolicyPlan {
    pub columns: Vec<FieldPolicyEntry>,
    pub replaceable_columns: Vec<String>,
    pub protected_columns: Vec<String>,
    pub unknown_columns: Vec<String>,
}

/// 被拒绝替换的列与原因说明。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SanitizeSelectionRejection {
    pub column: String,
    pub classification: String,
    pub reason: String,
    pub impact: String,
}

/// 副本中仍会保留的未替换列摘要。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemainingSensitiveColumn {
    pub input_column: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canonical_name: Option<String>,
    pub classification: ColumnProtectionClass,
    pub category: SensitiveCategory,
    pub category_label: String,
    pub reason: String,
}

/// 合法选择后的剩余敏感类别预演。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemainingSensitivityPreview {
    pub selected_columns: Vec<String>,
    pub remaining_columns: Vec<RemainingSensitiveColumn>,
    pub remaining_categories: Vec<SensitiveCategory>,
    pub anonymization_disclaimer: String,
}

/// 从规则、目标、键和模板读取依赖，列出可替换、受保护和未知字段。
pub fn analyze_replace_policy(
    input_headers: &[String],
    contract: &CompareContract,
    target: &FrozenTarget,
    template_deps: Option<&TemplateDependencySpec>,
) -> SanitizePolicyPlan {
    let field_types: BTreeMap<&str, FieldType> = contract
        .fields
        .iter()
        .map(|f| (f.canonical_name.as_str(), f.field_type))
        .collect();

    let key_set: BTreeSet<&str> = contract.business_keys.iter().map(String::as_str).collect();
    let target_fields: BTreeSet<&str> = target
        .conditions
        .iter()
        .filter_map(|c| c.field.as_deref())
        .collect();
    let protected_target_set: BTreeSet<&str> = contract
        .protected_target_fields
        .iter()
        .map(String::as_str)
        .collect();
    let allowed_change_fields: BTreeSet<&str> = contract
        .allowed_changes
        .iter()
        .map(|r| r.field.as_str())
        .collect();

    // 收集独立业务断言直接/间接依赖的全部规范字段
    let mut assertion_deps: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for spec in &contract.assertions {
        let touched: Vec<&str> = match &spec.check {
            BusinessAssertionKind::Required { field }
            | BusinessAssertionKind::Range { field, .. }
            | BusinessAssertionKind::EnumValues { field, .. } => vec![field.as_str()],
            BusinessAssertionKind::Unique { fields } => fields.iter().map(String::as_str).collect(),
            BusinessAssertionKind::QtyTimesPriceEqualsAmount {
                qty_field,
                unit_price_field,
                amount_field,
                ..
            } => vec![
                qty_field.as_str(),
                unit_price_field.as_str(),
                amount_field.as_str(),
            ],
        };
        for field in touched {
            assertion_deps
                .entry(field.to_string())
                .or_default()
                .push(spec.rule_id.clone());
        }
    }

    let template_canonical: BTreeSet<&str> = template_deps
        .map(|t| {
            t.required_canonical_fields
                .iter()
                .map(String::as_str)
                .collect()
        })
        .unwrap_or_default();
    let template_inputs: BTreeSet<&str> = template_deps
        .map(|t| {
            t.required_input_columns
                .iter()
                .map(String::as_str)
                .collect()
        })
        .unwrap_or_default();
    let template_name = template_deps
        .map(|t| t.template_name.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("导入/案例模板");

    let mut columns = Vec::with_capacity(input_headers.len());
    let mut replaceable_columns = Vec::new();
    let mut protected_columns = Vec::new();
    let mut unknown_columns = Vec::new();

    for header in input_headers {
        let canonical = contract.input_mapping.get(header).cloned();
        let mut dependencies = Vec::new();

        if template_inputs.contains(header.as_str()) {
            dependencies.push(ColumnDependency {
                kind: DependencyKind::TemplateDependency,
                detail: format!("被模板 `{template_name}` 声明为输入必需列"),
            });
        }

        match canonical.as_deref() {
            None => {
                if dependencies.is_empty() {
                    dependencies.push(ColumnDependency {
                        kind: DependencyKind::UnknownColumn,
                        detail: format!(
                            "输入列 `{header}` 未出现在比较契约 input_mapping 中，无法确认导入器是否隐式依赖"
                        ),
                    });
                    unknown_columns.push(header.clone());
                    columns.push(FieldPolicyEntry {
                        input_column: header.clone(),
                        canonical_name: None,
                        field_type: None,
                        classification: ColumnProtectionClass::Unknown,
                        dependencies,
                        sensitive_category: SensitiveCategory::UnknownUnmappedColumn,
                        impact_explanation:
                            "未知列未受契约建模，擅自替换可能破坏导入器隐式分支或校验，默认禁止替换"
                                .into(),
                    });
                } else {
                    protected_columns.push(header.clone());
                    columns.push(FieldPolicyEntry {
                        input_column: header.clone(),
                        canonical_name: None,
                        field_type: None,
                        classification: ColumnProtectionClass::Protected,
                        dependencies,
                        sensitive_category: SensitiveCategory::RuleDependentData,
                        impact_explanation: format!(
                            "输入列 `{header}` 被模板 `{template_name}` 锁定为必需列，替换会破坏复现或正向预期"
                        ),
                    });
                }
            }
            Some(canon) => {
                let field_type = field_types.get(canon).copied();
                if field_type.is_none() {
                    dependencies.push(ColumnDependency {
                        kind: DependencyKind::UnknownColumn,
                        detail: format!("映射到的规范字段 `{canon}` 未在契约 fields 中定义"),
                    });
                    unknown_columns.push(header.clone());
                    columns.push(FieldPolicyEntry {
                        input_column: header.clone(),
                        canonical_name: Some(canon.to_string()),
                        field_type: None,
                        classification: ColumnProtectionClass::Unknown,
                        dependencies,
                        sensitive_category: SensitiveCategory::UnknownUnmappedColumn,
                        impact_explanation: "规范字段缺少类型定义，依赖关系不明确，禁止替换".into(),
                    });
                    continue;
                }

                if key_set.contains(canon) {
                    dependencies.push(ColumnDependency {
                        kind: DependencyKind::BusinessKey,
                        detail: format!("`{canon}` 是比较契约业务键，用于跨版本对齐与目标匹配"),
                    });
                }
                if target_fields.contains(canon) {
                    dependencies.push(ColumnDependency {
                        kind: DependencyKind::TargetField,
                        detail: format!("`{canon}` 是当前冻结差异目标的直接比对字段"),
                    });
                }
                if protected_target_set.contains(canon) {
                    dependencies.push(ColumnDependency {
                        kind: DependencyKind::ProtectedTargetField,
                        detail: format!("`{canon}` 已列入契约受保护目标依赖字段"),
                    });
                }
                if allowed_change_fields.contains(canon) {
                    dependencies.push(ColumnDependency {
                        kind: DependencyKind::AllowedChangeDependency,
                        detail: format!("`{canon}` 被允许变化规则引用，替换可能改变审批匹配结果"),
                    });
                }
                if let Some(rules) = assertion_deps.get(canon) {
                    dependencies.push(ColumnDependency {
                        kind: DependencyKind::AssertionDependency,
                        detail: format!(
                            "`{canon}` 被独立业务断言（{}）直接或间接依赖",
                            rules.join(", ")
                        ),
                    });
                }
                if template_canonical.contains(canon) {
                    dependencies.push(ColumnDependency {
                        kind: DependencyKind::TemplateDependency,
                        detail: format!("`{canon}` 被模板 `{template_name}` 列为必需依赖字段"),
                    });
                }

                if dependencies.is_empty() {
                    replaceable_columns.push(header.clone());
                    columns.push(FieldPolicyEntry {
                        input_column: header.clone(),
                        canonical_name: Some(canon.to_string()),
                        field_type,
                        classification: ColumnProtectionClass::Replaceable,
                        dependencies,
                        sensitive_category: SensitiveCategory::UnselectedTextOrMetadata,
                        impact_explanation: "非业务键、非目标字段且无规则/模板依赖，可由用户显式勾选后生成替代副本并重新验证".into(),
                    });
                } else {
                    let sensitive_category = if key_set.contains(canon) {
                        SensitiveCategory::BusinessIdentifier
                    } else if target_fields.contains(canon) || protected_target_set.contains(canon)
                    {
                        SensitiveCategory::TargetValue
                    } else {
                        SensitiveCategory::RuleDependentData
                    };
                    let impact = dependencies
                        .iter()
                        .map(|d| d.detail.as_str())
                        .collect::<Vec<_>>()
                        .join("；");
                    protected_columns.push(header.clone());
                    columns.push(FieldPolicyEntry {
                        input_column: header.clone(),
                        canonical_name: Some(canon.to_string()),
                        field_type,
                        classification: ColumnProtectionClass::Protected,
                        dependencies,
                        sensitive_category,
                        impact_explanation: format!(
                            "禁止替换：{impact}；修改该列会导致目标无法对齐、断言失效或复现结论失真"
                        ),
                    });
                }
            }
        }
    }

    SanitizePolicyPlan {
        columns,
        replaceable_columns,
        protected_columns,
        unknown_columns,
    }
}

/// 校验用户明确选择的待替换列。
///
/// 选择受保护列、未知列、不存在列或空选均被拒绝并解释影响；
/// 校验通过时返回副本仍保留的敏感类别预演。
pub fn validate_replace_selection(
    plan: &SanitizePolicyPlan,
    selected_columns: &[String],
) -> Result<RemainingSensitivityPreview, Vec<SanitizeSelectionRejection>> {
    if selected_columns.is_empty() {
        return Err(vec![SanitizeSelectionRejection {
            column: String::new(),
            classification: "empty_selection".into(),
            reason: "未选择任何可替换列".into(),
            impact: "必须由用户显式指定至少一个可替换列，禁止空操作或隐式全选".into(),
        }]);
    }

    let index: BTreeMap<&str, &FieldPolicyEntry> = plan
        .columns
        .iter()
        .map(|entry| (entry.input_column.as_str(), entry))
        .collect();

    let mut rejections = Vec::new();
    let mut normalized_selected = Vec::new();
    let mut seen = BTreeSet::new();

    for col in selected_columns {
        if !seen.insert(col.as_str()) {
            continue;
        }
        match index.get(col.as_str()) {
            None => rejections.push(SanitizeSelectionRejection {
                column: col.clone(),
                classification: "missing".into(),
                reason: format!("输入表头中不存在列 `{col}`"),
                impact: "未知列名无法核对依赖关系，已拒绝替换".into(),
            }),
            Some(entry) => match entry.classification {
                ColumnProtectionClass::Replaceable => normalized_selected.push(col.clone()),
                ColumnProtectionClass::Protected => rejections.push(SanitizeSelectionRejection {
                    column: col.clone(),
                    classification: "protected".into(),
                    reason: entry
                        .dependencies
                        .iter()
                        .map(|d| d.detail.as_str())
                        .collect::<Vec<_>>()
                        .join("；"),
                    impact: entry.impact_explanation.clone(),
                }),
                ColumnProtectionClass::Unknown => rejections.push(SanitizeSelectionRejection {
                    column: col.clone(),
                    classification: "unknown".into(),
                    reason: entry
                        .dependencies
                        .iter()
                        .map(|d| d.detail.as_str())
                        .collect::<Vec<_>>()
                        .join("；"),
                    impact: entry.impact_explanation.clone(),
                }),
            },
        }
    }

    if !rejections.is_empty() {
        return Err(rejections);
    }

    let selected_set: BTreeSet<&str> = normalized_selected.iter().map(String::as_str).collect();
    let mut remaining_columns = Vec::new();
    let mut categories = BTreeSet::new();

    for entry in &plan.columns {
        if selected_set.contains(entry.input_column.as_str()) {
            continue;
        }
        categories.insert(entry.sensitive_category);
        let reason = match entry.classification {
            ColumnProtectionClass::Protected => entry
                .dependencies
                .iter()
                .map(|d| d.detail.as_str())
                .collect::<Vec<_>>()
                .join("；"),
            ColumnProtectionClass::Unknown => "未映射未知列，保持原样以防破坏隐式逻辑".into(),
            ColumnProtectionClass::Replaceable => {
                "属于可替换列但用户本次未勾选，副本中仍保留原值".into()
            }
        };
        remaining_columns.push(RemainingSensitiveColumn {
            input_column: entry.input_column.clone(),
            canonical_name: entry.canonical_name.clone(),
            classification: entry.classification,
            category: entry.sensitive_category,
            category_label: entry.sensitive_category.label().into(),
            reason,
        });
    }

    Ok(RemainingSensitivityPreview {
        selected_columns: normalized_selected,
        remaining_columns,
        remaining_categories: categories.into_iter().collect(),
        anonymization_disclaimer: "仅对用户明确选中的非关键列执行一致替换；业务键、目标字段、规则依赖列、未选中列及文件名/行号结构仍可能携带敏感信息，本副本不能宣称已完全匿名，外发前须人工复核。".into(),
    })
}
