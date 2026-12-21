//! 独立业务检查引擎与十进制容差边界判定（D1-13，覆盖 F04-T01、F04-T02）。
//!
//! 关键约束（对齐 F04 与 docs/04.md）：
//! - 对 A、B 或 C 分别独立执行断言，绝不把 A 默认视为真值；
//! - 忽略字段（`ignored_fields`）绝不能抹掉独立业务规则失败；
//! - 容差边界严格执行 `|left - right| <= tolerance`（相等即通过并保留原值，超出最小单位即失败）；
//! - 数量 × 单价 = 合计 明确先精确相乘、再按合计字段精度舍入，最后与合计值做容差比较。

use std::collections::BTreeMap;
use std::str::FromStr;

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::canonical::{apply_decimal_spec, CanonicalValue, CompositeKey};
use crate::rules::{AssertionSeverity, BusinessAssertionKind, CompiledContract, FieldRuleSpec};

/// 一条已规范化的单侧记录（供独立断言与差异引擎共用）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CanonicalRecord {
    pub ordinal: u64,
    pub fields: BTreeMap<String, CanonicalValue>,
}

/// 单条独立业务规则失败证据。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssertionFailure {
    pub side: String,
    pub rule_id: String,
    pub severity: AssertionSeverity,
    pub ordinal: u64,
    pub field: String,
    pub observed_value: String,
    pub reason: String,
}

/// 单侧独立业务检查汇总结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SideAssertionReport {
    pub side: String,
    pub checked_rows: u64,
    pub failures: Vec<AssertionFailure>,
}

impl SideAssertionReport {
    pub fn blocking_failure_count(&self) -> usize {
        self.failures
            .iter()
            .filter(|f| f.severity == AssertionSeverity::Blocking)
            .count()
    }
}

/// 单个字段的精确比较结果（区分完全一致、容差内通过且保留原值、明确差异）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum FieldComparisonOutcome {
    ExactEqual,
    /// 绝对差 `<= tolerance`：判定通过，但完整保留两侧原值与实际偏差以供审计。
    WithinTolerance {
        left_value: String,
        right_value: String,
        abs_diff: String,
        tolerance: String,
    },
    /// 存在差异（含超出容差哪怕最小单位）。
    Different {
        left_value: String,
        right_value: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        abs_diff: Option<String>,
    },
}

impl FieldComparisonOutcome {
    pub fn is_equal_or_within_tolerance(&self) -> bool {
        matches!(self, Self::ExactEqual | Self::WithinTolerance { .. })
    }
}

/// 按字段规则比较两个规范值，显式处理十进制绝对容差并保留原值。
pub fn compare_canonical_values(
    left: &CanonicalValue,
    right: &CanonicalValue,
    spec: &FieldRuleSpec,
) -> FieldComparisonOutcome {
    if left == right {
        return FieldComparisonOutcome::ExactEqual;
    }

    // 若双方都是 Decimal 且字段声明了绝对容差，严格按 |left - right| <= tolerance 判定
    if let (CanonicalValue::Decimal(ld), CanonicalValue::Decimal(rd)) = (left, right) {
        let diff = (*ld - *rd).abs();
        if let Some(tol_str) = spec
            .decimal
            .as_ref()
            .and_then(|d| d.abs_tolerance.as_deref())
        {
            if let Ok(tol) = Decimal::from_str(tol_str) {
                if diff <= tol {
                    return FieldComparisonOutcome::WithinTolerance {
                        left_value: ld.to_string(),
                        right_value: rd.to_string(),
                        abs_diff: diff.to_string(),
                        tolerance: tol.to_string(),
                    };
                }
                return FieldComparisonOutcome::Different {
                    left_value: ld.to_string(),
                    right_value: rd.to_string(),
                    abs_diff: Some(diff.to_string()),
                };
            }
        }
        return FieldComparisonOutcome::Different {
            left_value: ld.to_string(),
            right_value: rd.to_string(),
            abs_diff: Some(diff.to_string()),
        };
    }

    FieldComparisonOutcome::Different {
        left_value: left.display_string(),
        right_value: right.display_string(),
        abs_diff: None,
    }
}

/// 在单侧快照记录上执行全部声明式独立业务断言。
///
/// 注意：`compiled.ignored_set` 不会屏蔽任何独立断言。
pub fn evaluate_side_assertions(
    side: &str,
    records: &[CanonicalRecord],
    compiled: &CompiledContract,
) -> SideAssertionReport {
    let mut failures = Vec::new();

    for spec in &compiled.contract.assertions {
        match &spec.check {
            BusinessAssertionKind::Required { field } => {
                for rec in records {
                    let val = rec.fields.get(field).unwrap_or(&CanonicalValue::Missing);
                    let missing = matches!(val, CanonicalValue::Missing | CanonicalValue::Null)
                        || matches!(val, CanonicalValue::Text(s) if s.is_empty());
                    if missing {
                        failures.push(AssertionFailure {
                            side: side.to_string(),
                            rule_id: spec.rule_id.clone(),
                            severity: spec.severity,
                            ordinal: rec.ordinal,
                            field: field.clone(),
                            observed_value: val.display_string(),
                            reason: format!("必填字段 `{field}` 缺失或为空"),
                        });
                    }
                }
            }
            BusinessAssertionKind::Unique { fields } => {
                let mut groups: BTreeMap<String, Vec<u64>> = BTreeMap::new();
                for rec in records {
                    if let Ok(key) = CompositeKey::build(fields, &rec.fields) {
                        groups.entry(key.token).or_default().push(rec.ordinal);
                    }
                }
                let joined_fields = fields.join("+");
                for ordinals in groups.values() {
                    if ordinals.len() > 1 {
                        for &ord in ordinals {
                            failures.push(AssertionFailure {
                                side: side.to_string(),
                                rule_id: spec.rule_id.clone(),
                                severity: spec.severity,
                                ordinal: ord,
                                field: joined_fields.clone(),
                                observed_value: format!("duplicate_group_size={}", ordinals.len()),
                                reason: format!(
                                    "字段组合 `{joined_fields}` 违反唯一性约束（同组共 {} 条）",
                                    ordinals.len()
                                ),
                            });
                        }
                    }
                }
            }
            BusinessAssertionKind::Range { field, min, max } => {
                let min_dec = min.as_deref().and_then(|s| Decimal::from_str(s).ok());
                let max_dec = max.as_deref().and_then(|s| Decimal::from_str(s).ok());
                for rec in records {
                    let val = rec.fields.get(field).unwrap_or(&CanonicalValue::Missing);
                    let Some(num) = val.as_decimal() else {
                        if !matches!(val, CanonicalValue::Null | CanonicalValue::Missing) {
                            failures.push(AssertionFailure {
                                side: side.to_string(),
                                rule_id: spec.rule_id.clone(),
                                severity: spec.severity,
                                ordinal: rec.ordinal,
                                field: field.clone(),
                                observed_value: val.display_string(),
                                reason: format!("字段 `{field}` 非数值，无法通过区间检查"),
                            });
                        }
                        continue;
                    };
                    if let Some(lo) = min_dec {
                        if num < lo {
                            failures.push(AssertionFailure {
                                side: side.to_string(),
                                rule_id: spec.rule_id.clone(),
                                severity: spec.severity,
                                ordinal: rec.ordinal,
                                field: field.clone(),
                                observed_value: num.to_string(),
                                reason: format!("字段 `{field}` 值 {num} 小于下界 {lo}"),
                            });
                        }
                    }
                    if let Some(hi) = max_dec {
                        if num > hi {
                            failures.push(AssertionFailure {
                                side: side.to_string(),
                                rule_id: spec.rule_id.clone(),
                                severity: spec.severity,
                                ordinal: rec.ordinal,
                                field: field.clone(),
                                observed_value: num.to_string(),
                                reason: format!("字段 `{field}` 值 {num} 大于上界 {hi}"),
                            });
                        }
                    }
                }
            }
            BusinessAssertionKind::EnumValues { field, allowed } => {
                for rec in records {
                    let val = rec.fields.get(field).unwrap_or(&CanonicalValue::Missing);
                    let disp = val.display_string();
                    if !allowed.iter().any(|a| a == &disp) {
                        failures.push(AssertionFailure {
                            side: side.to_string(),
                            rule_id: spec.rule_id.clone(),
                            severity: spec.severity,
                            ordinal: rec.ordinal,
                            field: field.clone(),
                            observed_value: disp.clone(),
                            reason: format!(
                                "字段 `{field}` 值 `{disp}` 不在允许枚举集合 {:?} 中",
                                allowed
                            ),
                        });
                    }
                }
            }
            BusinessAssertionKind::QtyTimesPriceEqualsAmount {
                qty_field,
                unit_price_field,
                amount_field,
                tolerance,
            } => {
                let tol = tolerance
                    .as_deref()
                    .and_then(|s| Decimal::from_str(s).ok())
                    .unwrap_or(Decimal::ZERO);
                let amount_decimal_spec = compiled
                    .field_index
                    .get(amount_field)
                    .and_then(|f| f.decimal.as_ref());

                for rec in records {
                    let qty = rec
                        .fields
                        .get(qty_field)
                        .and_then(CanonicalValue::as_decimal);
                    let price = rec
                        .fields
                        .get(unit_price_field)
                        .and_then(CanonicalValue::as_decimal);
                    let amount = rec
                        .fields
                        .get(amount_field)
                        .and_then(CanonicalValue::as_decimal);

                    let (Some(q), Some(p), Some(a)) = (qty, price, amount) else {
                        failures.push(AssertionFailure {
                            side: side.to_string(),
                            rule_id: spec.rule_id.clone(),
                            severity: spec.severity,
                            ordinal: rec.ordinal,
                            field: amount_field.clone(),
                            observed_value: "<incomplete_operands>".to_string(),
                            reason: format!(
                                "乘积校验缺少有效数值操作数（{qty_field}, {unit_price_field}, {amount_field}）"
                            ),
                        });
                        continue;
                    };

                    // 明确舍入次序：先精确相乘，再按合计字段精度舍入，最后与实测合计比对容差
                    let Some(raw_product) = q.checked_mul(p) else {
                        failures.push(AssertionFailure {
                            side: side.to_string(),
                            rule_id: spec.rule_id.clone(),
                            severity: spec.severity,
                            ordinal: rec.ordinal,
                            field: amount_field.clone(),
                            observed_value: format!("{q}*{p}"),
                            reason: "数量乘单价发生十进制溢出".to_string(),
                        });
                        continue;
                    };
                    let expected = apply_decimal_spec(raw_product, amount_decimal_spec);
                    let diff = (expected - a).abs();
                    if diff > tol {
                        failures.push(AssertionFailure {
                            side: side.to_string(),
                            rule_id: spec.rule_id.clone(),
                            severity: spec.severity,
                            ordinal: rec.ordinal,
                            field: amount_field.clone(),
                            observed_value: a.to_string(),
                            reason: format!(
                                "{qty_field}({q}) * {unit_price_field}({p}) 舍入后预期 {expected}，实际 {a}，差额 {diff} 超出容差 {tol}"
                            ),
                        });
                    }
                }
            }
        }
    }

    // 稳定排序便于对比和回归测试
    failures.sort_by(|a, b| {
        a.ordinal
            .cmp(&b.ordinal)
            .then_with(|| a.rule_id.cmp(&b.rule_id))
            .then_with(|| a.field.cmp(&b.field))
    });

    SideAssertionReport {
        side: side.to_string(),
        checked_rows: records.len() as u64,
        failures,
    }
}
