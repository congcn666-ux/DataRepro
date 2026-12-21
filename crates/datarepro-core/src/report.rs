//! 统一报告摘要模型与默认敏感遮盖（D2-08，覆盖 F15-T01）。
//!
//! 关键原则（对齐 F15 与 docs/04.md）：
//! - HTML、JSON、CLI 与桌面端共用同一份 `ReportSummaryModel` 作为唯一事实源；
//! - 默认遮盖敏感业务键（报告内临时编号 `KEY-0001`...，同一键在同一报告内一致对应，跨报告不导出映射表）；
//! - 默认不含原表、精简表、字段原值、绝对本机路径与外部原始日志；
//! - 明确列出版本、规则、读取口径、声明范围、统计、允许项、截断提示、结构化诊断与未执行步骤。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::contract::{CommitStatus, SnapshotSourceKind};
use crate::diff::{DiffItem, DiffKind, DiffSeverity, DiffSummary};
use crate::lifecycle::{RunOutcome, RunStatus};

/// 默认报告预览条数上限。
pub const DEFAULT_REPORT_PREVIEW_LIMIT: usize = 50;
/// 报告预览条数硬上限（避免单份离线报告无限膨胀）。
pub const MAX_REPORT_PREVIEW_LIMIT: usize = 200;

/// 报告生成与遮盖选项（默认全部安全遮盖）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportBuildOptions {
    /// 是否包含字段原始展示值（默认 false，必须由用户显式确认才允许开启）。
    pub include_raw_values: bool,
    /// 预览明细最大条数（1..=200，默认 50）。
    pub preview_limit: usize,
}

impl Default for ReportBuildOptions {
    fn default() -> Self {
        Self {
            include_raw_values: false,
            preview_limit: DEFAULT_REPORT_PREVIEW_LIMIT,
        }
    }
}

/// 报告内临时业务键编号分配器（仅驻留单次构建内存，绝不落盘或导出）。
#[derive(Debug, Default)]
pub struct ReportKeyAliaser {
    next_index: u64,
    token_to_alias: BTreeMap<String, String>,
}

impl ReportKeyAliaser {
    pub fn alias_for(&mut self, key_token: &str) -> String {
        if let Some(existing) = self.token_to_alias.get(key_token) {
            return existing.clone();
        }
        self.next_index += 1;
        let alias = if key_token.starts_with("__invalid_left_") {
            format!("INV-L-{:04}", self.next_index)
        } else if key_token.starts_with("__invalid_right_") {
            format!("INV-R-{:04}", self.next_index)
        } else {
            format!("KEY-{:04}", self.next_index)
        };
        self.token_to_alias
            .insert(key_token.to_string(), alias.clone());
        alias
    }

    pub fn mapped_key_count(&self) -> usize {
        self.token_to_alias.len()
    }
}

/// 报告中的运行元信息段。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportRunSection {
    pub run_id: String,
    pub mode: String,
    pub status: RunStatus,
    pub outcome: RunOutcome,
    pub exit_code: i32,
    pub baseline_label: String,
    pub candidate_label: String,
    pub run_created_at: String,
}

/// 报告中的规则与版本绑定段。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportRuleProfileSection {
    pub profile_id: String,
    pub profile_revision: u32,
    pub profile_digest: String,
}

/// 报告中的读取口径与提交可信度段（绝不含绝对路径）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportReadScopeSection {
    pub left_source_kind: SnapshotSourceKind,
    pub right_source_kind: SnapshotSourceKind,
    pub left_commit_status: CommitStatus,
    pub right_commit_status: CommitStatus,
    pub left_row_count: Option<u64>,
    pub right_row_count: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left_records_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub right_records_digest: Option<String>,
}

/// 报告中的声明比较范围段。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportDeclaredScopeSection {
    pub business_keys: Vec<String>,
    pub total_declared_fields: usize,
    pub ignored_fields: Vec<String>,
    pub allowed_change_rules: usize,
    pub business_assertions: usize,
}

/// 报告中的约简能力说明段。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportReductionSection {
    pub allowed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled_reason: Option<String>,
}

/// 报告中的预览差异条目（默认遮盖键原文与字段原值）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportDiffPreviewItem {
    pub diff_id: String,
    pub kind: DiffKind,
    pub severity: DiffSeverity,
    /// 报告内稳定编号（如 `KEY-0001`），仅在遮盖关闭时可选附带可读键值。
    pub key_alias: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    pub left_ordinals: Vec<u64>,
    pub right_ordinals: Vec<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left_display: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub right_display: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matched_rule_id: Option<String>,
    pub note: String,
}

/// 预览截断元信息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportTruncationInfo {
    pub total_diff_items: u64,
    pub shown_diff_items: usize,
    pub preview_limit: usize,
    pub truncated: bool,
}

/// 脱敏后的结构化诊断条目（剥离绝对路径与原始外部日志）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportDiagnosticItem {
    pub side: String,
    pub stage: String,
    pub code: String,
    pub summary: String,
}

/// 统一离线报告摘要模型（HTML、JSON、CLI、桌面端共用）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportSummaryModel {
    pub protocol: u32,
    pub report_id: String,
    pub generated_at: String,
    pub masking_applied: bool,
    pub includes_raw_values: bool,
    pub includes_raw_attachments: bool,
    pub run: ReportRunSection,
    pub rule_profile: ReportRuleProfileSection,
    pub read_scope: ReportReadScopeSection,
    pub declared_scope: ReportDeclaredScopeSection,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<DiffSummary>,
    pub reduction_capability: ReportReductionSection,
    pub truncation: ReportTruncationInfo,
    pub preview_items: Vec<ReportDiffPreviewItem>,
    pub allowed_items_preview: Vec<ReportDiffPreviewItem>,
    pub diagnostics: Vec<ReportDiagnosticItem>,
    pub unexecuted_steps: Vec<String>,
    pub limitations: Vec<String>,
}

/// 将单条原始 `DiffItem` 按遮盖选项转换为报告安全条目。
pub fn mask_diff_item_for_report(
    item: &DiffItem,
    aliaser: &mut ReportKeyAliaser,
    include_raw_values: bool,
) -> ReportDiffPreviewItem {
    let key_alias = aliaser.alias_for(&item.key_token);
    let (left_display, right_display) = if include_raw_values {
        (item.left_value.clone(), item.right_value.clone())
    } else {
        (
            item.left_value.as_ref().map(|_| "[已遮盖]".to_string()),
            item.right_value.as_ref().map(|_| "[已遮盖]".to_string()),
        )
    };

    // 默认遮盖模式下不使用可能拼接了原值或原始报错细节的自由文本，仅使用结构化模板
    let note = if include_raw_values {
        sanitize_text_remove_paths(&item.detail)
    } else {
        structured_masked_note(item)
    };

    ReportDiffPreviewItem {
        diff_id: item.diff_id.clone(),
        kind: item.kind,
        severity: item.severity,
        key_alias,
        field: item.field.clone(),
        left_ordinals: item.left_ordinals.clone(),
        right_ordinals: item.right_ordinals.clone(),
        left_display,
        right_display,
        matched_rule_id: item.matched_rule_id.clone(),
        note,
    }
}

fn structured_masked_note(item: &DiffItem) -> String {
    match item.kind {
        DiffKind::AmbiguousGroup => format!(
            "重复键歧义组（左侧 {} 行、右侧 {} 行，已隔离不自动配对）",
            item.left_ordinals.len(),
            item.right_ordinals.len()
        ),
        DiffKind::InvalidKeyLeft => "左侧业务键缺失或为空，归入不可比区域".to_string(),
        DiffKind::InvalidKeyRight => "右侧业务键缺失或为空，归入不可比区域".to_string(),
        DiffKind::Missing => "仅基准侧存在，待测侧缺失".to_string(),
        DiffKind::Added => "仅待测侧存在（新增）".to_string(),
        DiffKind::Modified => match &item.field {
            Some(f) => format!("字段 `{f}` 存在未批准差异（值已遮盖）"),
            None => "存在未批准字段差异（值已遮盖）".to_string(),
        },
        DiffKind::AllowedChange => match (&item.field, &item.matched_rule_id) {
            (Some(f), Some(rid)) => format!("字段 `{f}` 命中允许变化规则 `{rid}`（值已遮盖）"),
            (Some(f), None) => format!("字段 `{f}` 命中允许变化规则（值已遮盖）"),
            _ => "命中允许变化规则（值已遮盖）".to_string(),
        },
    }
}

/// 对诊断摘要执行脱敏：
/// - 遮盖模式下严禁透传任意自由诊断原文（可能混入文件名、绝对路径、货号或外部进程 stderr），
///   只返回按 `(side, stage, code)` 映射的结构化安全提示；
/// - 即使非遮盖模式也强制剥离本机绝对路径（Windows 盘符路径、UNC 路径与 POSIX 绝对路径）。
pub fn sanitize_diagnostic_for_report(
    side: &str,
    stage: &str,
    code: &str,
    raw_message: &str,
    include_raw_values: bool,
) -> ReportDiagnosticItem {
    let summary = if include_raw_values {
        sanitize_text_remove_paths(raw_message)
    } else {
        match code {
            "LEFT_SNAPSHOT_FAILED" => {
                "基准侧（左侧）结果快照未能通过格式或完整性校验，已停止比较且未生成假缺失"
                    .to_string()
            }
            "RIGHT_SNAPSHOT_FAILED" => {
                "待测侧（右侧）结果快照未能通过格式或完整性校验，已停止比较且未生成假缺失"
                    .to_string()
            }
            _ => format!(
                "阶段 `{stage}`（侧 `{side}`）发生受控错误（代码 `{code}`，原始本机诊断已遮盖）"
            ),
        }
    };
    ReportDiagnosticItem {
        side: side.to_string(),
        stage: stage.to_string(),
        code: code.to_string(),
        summary,
    }
}

/// 从文本中剥离 Windows 盘符路径（`C:\...`、`F:/...`）、UNC 路径（`\\host\...`）与 POSIX 绝对路径。
pub fn sanitize_text_remove_paths(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let chars: Vec<char> = input.chars().collect();
    let len = chars.len();
    let mut i = 0;

    while i < len {
        // 1. 检测 Windows 盘符绝对路径：<ASCII字母>:\ 或 <ASCII字母>:/
        if i + 2 < len
            && chars[i].is_ascii_alphabetic()
            && chars[i + 1] == ':'
            && (chars[i + 2] == '\\' || chars[i + 2] == '/')
        {
            out.push_str("<local-path>");
            i += 3;
            while i < len && !is_path_delimiter(chars[i]) {
                i += 1;
            }
            continue;
        }
        // 2. 检测 UNC 路径：\\server\...
        if i + 2 < len
            && chars[i] == '\\'
            && chars[i + 1] == '\\'
            && !is_path_delimiter(chars[i + 2])
        {
            out.push_str("<local-path>");
            i += 2;
            while i < len && !is_path_delimiter(chars[i]) {
                i += 1;
            }
            continue;
        }
        // 3. 检测 POSIX 绝对路径（前导空白或起始位置后的 `/dir/...`）
        if chars[i] == '/'
            && (i == 0 || is_path_prefix_boundary(chars[i - 1]))
            && i + 1 < len
            && (chars[i + 1].is_ascii_alphanumeric() || chars[i + 1] == '_' || chars[i + 1] == '.')
        {
            // 仅当后续存在第二个 `/` 才认定为绝对路径（避免误杀 `0/1` 这类比例写法）
            let mut j = i + 1;
            let mut has_second_slash = false;
            while j < len && !is_path_delimiter(chars[j]) {
                if chars[j] == '/' {
                    has_second_slash = true;
                }
                j += 1;
            }
            if has_second_slash {
                out.push_str("<local-path>");
                i = j;
                continue;
            }
        }

        out.push(chars[i]);
        i += 1;
    }

    out
}

fn is_path_delimiter(c: char) -> bool {
    c.is_whitespace()
        || matches!(
            c,
            '"' | '\'' | ',' | ';' | ')' | ']' | '>' | '，' | '。' | '；'
        )
}

fn is_path_prefix_boundary(c: char) -> bool {
    c.is_whitespace() || matches!(c, '(' | '[' | '"' | '\'' | ':' | '=' | '：')
}
