//! 基于运行完成清单与差异库构建统一报告摘要模型（D2-08，覆盖 F15-T01）。

use std::fs;
use std::path::Path;

use chrono::Utc;
use datarepro_core::contract::{CommitStatus, SnapshotSourceKind};
use datarepro_core::diff::DiffKind;
use datarepro_core::report::{
    mask_diff_item_for_report, sanitize_diagnostic_for_report, ReportBuildOptions,
    ReportDeclaredScopeSection, ReportDiffPreviewItem, ReportKeyAliaser, ReportReadScopeSection,
    ReportReductionSection, ReportRuleProfileSection, ReportRunSection, ReportSummaryModel,
    ReportTruncationInfo, MAX_REPORT_PREVIEW_LIMIT,
};
use thiserror::Error;
use uuid::Uuid;

use crate::compare_service::CompareManifest;
use crate::diff_store::{DiffQueryFilter, DiffStore, DiffStoreError};
use crate::project_store::{ProjectStore, ProjectStoreError};

/// 报告摘要构建错误。
#[derive(Debug, Error)]
pub enum ReportBuildError {
    #[error("预览条数限制 `{0}` 非法，允许范围为 1..=200")]
    InvalidPreviewLimit(usize),
    #[error("未找到运行 `{0}` 的比较清单（可能尚未完成或制品已遗失）")]
    ManifestNotFound(String),
    #[error("比较清单 JSON 损坏: {0}")]
    CorruptedManifest(#[from] serde_json::Error),
    #[error("读取项目或运行失败: {0}")]
    Project(#[from] ProjectStoreError),
    #[error("读取差异数据库失败: {0}")]
    DiffStore(#[from] DiffStoreError),
    #[error("I/O 错误: {0}")]
    Io(#[from] std::io::Error),
}

/// 从项目目录中的指定 `run_id` 读取 `compare_manifest.json`（与可选 `diffs.sqlite`）并生成统一摘要模型。
pub fn build_report_summary_for_run(
    project: &ProjectStore,
    run_id: &str,
    options: &ReportBuildOptions,
) -> Result<ReportSummaryModel, ReportBuildError> {
    if options.preview_limit == 0 || options.preview_limit > MAX_REPORT_PREVIEW_LIMIT {
        return Err(ReportBuildError::InvalidPreviewLimit(options.preview_limit));
    }

    let manifest_path = project
        .root()
        .join("runs")
        .join(run_id)
        .join("compare_manifest.json");
    if !manifest_path.exists() {
        return Err(ReportBuildError::ManifestNotFound(run_id.to_string()));
    }

    let manifest_raw = fs::read_to_string(&manifest_path)?;
    let manifest: CompareManifest = serde_json::from_str(&manifest_raw)?;

    build_report_summary_from_manifest(project.root(), &manifest, options)
}

/// 从已加载的 `CompareManifest` 与项目根目录构建 `ReportSummaryModel`。
pub fn build_report_summary_from_manifest(
    project_root: &Path,
    manifest: &CompareManifest,
    options: &ReportBuildOptions,
) -> Result<ReportSummaryModel, ReportBuildError> {
    if options.preview_limit == 0 || options.preview_limit > MAX_REPORT_PREVIEW_LIMIT {
        return Err(ReportBuildError::InvalidPreviewLimit(options.preview_limit));
    }

    let mut aliaser = ReportKeyAliaser::default();
    let mut preview_items: Vec<ReportDiffPreviewItem> = Vec::new();
    let mut allowed_items_preview: Vec<ReportDiffPreviewItem> = Vec::new();
    let mut limitations: Vec<String> = Vec::new();

    if !options.include_raw_values {
        limitations.push(
            "默认安全遮盖模式：已使用报告内临时键编号并遮盖字段原值、本机路径与原始外部日志"
                .to_string(),
        );
    } else {
        limitations.push(
            "已按用户显式确认包含字段原值（不含原始输入附件，已剥离本机绝对路径）".to_string(),
        );
    }

    if manifest.left_source_kind == SnapshotSourceKind::ExternalExport
        || manifest.right_source_kind == SnapshotSourceKind::ExternalExport
        || manifest.left_commit_status == CommitStatus::Unverified
        || manifest.right_commit_status == CommitStatus::Unverified
    {
        limitations.push(
            "离线外部导出结果未经真实导入事务提交验证（source_kind=external_export, commit_status=unverified）"
                .to_string(),
        );
    }

    if manifest.left_source_kind == SnapshotSourceKind::CommittedImport
        || manifest.right_source_kind == SnapshotSourceKind::CommittedImport
    {
        limitations.push("本次为样例或本机登记适配器接入，不能代替真实导入器试点。".to_string());
    }

    if !manifest.reduction_allowed {
        if let Some(ref reason) = manifest.reduction_disabled_reason {
            limitations.push(reason.clone());
        } else {
            limitations.push("本次运行不支持自动行级约简".to_string());
        }
    }

    // 读取差异预览明细（如存在 diffs.sqlite）
    let mut total_diff_items = manifest.total_diff_items;
    if let Some(ref rel_diff_db) = manifest.diffs_db_relative_path {
        let diff_db_abs = project_root.join(rel_diff_db);
        if diff_db_abs.exists() {
            let diff_store = DiffStore::open(&diff_db_abs)?;
            let page = diff_store.query_diffs(
                &manifest.run_id,
                &DiffQueryFilter::default(),
                None,
                Some(options.preview_limit),
            )?;
            total_diff_items = page.total_matched;
            for item in &page.items {
                preview_items.push(mask_diff_item_for_report(
                    item,
                    &mut aliaser,
                    options.include_raw_values,
                ));
            }

            // 单独拉取允许变化项预览，确保与主预览列表共享同一个 aliaser（同键编号一致！）
            let allowed_filter = DiffQueryFilter {
                kinds: Some(vec![DiffKind::AllowedChange]),
                field: None,
                key_query: None,
            };
            let allowed_page = diff_store.query_diffs(
                &manifest.run_id,
                &allowed_filter,
                None,
                Some(options.preview_limit),
            )?;
            for item in &allowed_page.items {
                allowed_items_preview.push(mask_diff_item_for_report(
                    item,
                    &mut aliaser,
                    options.include_raw_values,
                ));
            }
        } else {
            limitations
                .push("差异明细库文件已缺失，仅保留清单统计摘要，无法展示或重放明细".to_string());
        }
    } else if manifest.summary.is_none() {
        limitations.push("执行阶段提前失败，未执行双快照差异归并，因此不输出差异明细".to_string());
    }

    let diagnostics = manifest
        .diagnostics
        .iter()
        .map(|d| {
            sanitize_diagnostic_for_report(
                &d.side,
                &d.stage,
                &d.code,
                &d.message,
                options.include_raw_values,
            )
        })
        .collect();

    let shown_diff_items = preview_items.len();
    let truncated = total_diff_items > shown_diff_items as u64;

    Ok(ReportSummaryModel {
        protocol: 1,
        report_id: format!("rpt_{}", Uuid::new_v4().simple()),
        generated_at: Utc::now().to_rfc3339(),
        masking_applied: !options.include_raw_values,
        includes_raw_values: options.include_raw_values,
        includes_raw_attachments: false,
        run: ReportRunSection {
            run_id: manifest.run_id.clone(),
            mode: manifest.mode.clone(),
            status: manifest.status,
            outcome: manifest.outcome,
            exit_code: manifest.exit_code,
            baseline_label: manifest.baseline_label.clone(),
            candidate_label: manifest.candidate_label.clone(),
            run_created_at: manifest.created_at.clone(),
        },
        rule_profile: ReportRuleProfileSection {
            profile_id: manifest.profile_id.clone(),
            profile_revision: manifest.profile_revision,
            profile_digest: manifest.profile_digest.clone(),
        },
        read_scope: ReportReadScopeSection {
            left_source_kind: manifest.left_source_kind,
            right_source_kind: manifest.right_source_kind,
            left_commit_status: manifest.left_commit_status,
            right_commit_status: manifest.right_commit_status,
            left_row_count: manifest.left_snapshot.as_ref().map(|s| s.row_count),
            right_row_count: manifest.right_snapshot.as_ref().map(|s| s.row_count),
            left_records_digest: manifest
                .left_snapshot
                .as_ref()
                .map(|s| s.records_digest.clone()),
            right_records_digest: manifest
                .right_snapshot
                .as_ref()
                .map(|s| s.records_digest.clone()),
        },
        declared_scope: ReportDeclaredScopeSection {
            business_keys: manifest.declared_scope.business_keys.clone(),
            total_declared_fields: manifest.declared_scope.total_declared_fields,
            ignored_fields: manifest.declared_scope.ignored_fields.clone(),
            allowed_change_rules: manifest.declared_scope.allowed_change_rules,
            business_assertions: manifest.declared_scope.business_assertions,
        },
        summary: manifest.summary.clone(),
        reduction_capability: ReportReductionSection {
            allowed: manifest.reduction_allowed,
            disabled_reason: manifest.reduction_disabled_reason.clone(),
        },
        truncation: ReportTruncationInfo {
            total_diff_items,
            shown_diff_items,
            preview_limit: options.preview_limit,
            truncated,
        },
        preview_items,
        allowed_items_preview,
        diagnostics,
        unexecuted_steps: manifest.unexecuted_steps.clone(),
        limitations,
    })
}
