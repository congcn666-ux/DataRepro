//! 离线双快照比较编排服务（D2-07，覆盖 F08、F16-T02）。
//!
//! 职责：
//! - 组合项目写锁、规则修订冻结、输入拷贝、双侧快照接收与原子发布、流式归并与差异持久化；
//! - 严格区分执行状态（`RunStatus`）与业务结论（`RunOutcome`）；
//! - 离线双快照模式显式禁用自动约简（传入 `--reduce` 直接以退出码 2 拒绝）；
//! - 任一侧读取/解析/发布失败时立即止损为 `Failed` + `Error`（退出码 3），绝不进入归并产生假缺失；
//! - 同卷原子发布 `runs/<run_id>/compare_manifest.json` 供报告与历史模块消费。

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use chrono::Utc;
use datarepro_core::contract::{CommitStatus, ErrorCategory, SnapshotSourceKind};
use datarepro_core::diff::DiffSummary;
use datarepro_core::lifecycle::{RunOutcome, RunStatus};
use datarepro_core::project::ProjectMode;
use datarepro_core::rules::{compile_contract, CompareContract, CompiledContract};
use datarepro_core::tabular::CsvReadOptions;
use datarepro_core::ExitCode;
use rusqlite::params;
use serde::{Deserialize, Serialize};

use crate::artifact_publish::{
    ensure_artifacts_table, publish_staged_snapshot, PublishedSnapshotManifest,
};
use crate::diff_store::DiffStore;
use crate::hash::sha256_file_prefixed;
use crate::project_lock::{
    acquire_project_write_lock, release_project_write_lock, transition_run_state, OsProcessLiveness,
};
use crate::project_store::{ProjectStore, ProjectStoreError};
use crate::snapshot_store::{SnapshotSide, SnapshotStore};

/// 离线双快照比较请求。
#[derive(Debug, Clone)]
pub struct SnapshotCompareRequest {
    pub project_dir: PathBuf,
    pub left_path: PathBuf,
    pub right_path: PathBuf,
    /// 通过 JSON 文件传入的比较契约（与 `profile_id`+`revision` 二选一）。
    pub contract_path: Option<PathBuf>,
    /// 已在项目内冻结的规则配置 ID。
    pub profile_id: Option<String>,
    /// 已在项目内冻结的规则修订号。
    pub profile_revision: Option<u32>,
    pub baseline_label: String,
    pub candidate_label: String,
    /// 若用户误传 `--reduce`，离线快照模式必须明确拒绝（退出码 2）。
    pub request_reduce: bool,
    pub csv_options: CsvReadOptions,
}

/// 规则声明范围摘要（供报告与复核使用，不含原始敏感行内容）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeclaredCompareScope {
    pub business_keys: Vec<String>,
    pub total_declared_fields: usize,
    pub ignored_fields: Vec<String>,
    pub allowed_change_rules: usize,
    pub business_assertions: usize,
}

/// 单侧或步骤级结构化诊断（用于失败侧定位，不泄漏业务数据原值）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompareDiagnostic {
    pub side: String,
    pub stage: String,
    pub code: String,
    pub message: String,
}

/// 原子发布于 `runs/<run_id>/compare_manifest.json` 的运行完成/失败清单。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompareManifest {
    pub protocol: u32,
    pub run_id: String,
    pub project_id: String,
    pub mode: String,
    pub status: RunStatus,
    pub outcome: RunOutcome,
    pub exit_code: i32,
    pub reduction_allowed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reduction_disabled_reason: Option<String>,
    pub profile_id: String,
    pub profile_revision: u32,
    pub profile_digest: String,
    pub baseline_label: String,
    pub candidate_label: String,
    pub declared_scope: DeclaredCompareScope,
    pub left_source_kind: SnapshotSourceKind,
    pub right_source_kind: SnapshotSourceKind,
    pub left_commit_status: CommitStatus,
    pub right_commit_status: CommitStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left_invocation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub right_invocation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left_snapshot: Option<PublishedSnapshotManifest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub right_snapshot: Option<PublishedSnapshotManifest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<DiffSummary>,
    pub total_diff_items: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshots_db_relative_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diffs_db_relative_path: Option<String>,
    #[serde(default)]
    pub diagnostics: Vec<CompareDiagnostic>,
    #[serde(default)]
    pub unexecuted_steps: Vec<String>,
    pub created_at: String,
}

/// `compare` 命令最终结果（包含明确退出码与完整清单，哪怕是执行失败或差异/歧义）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompareRunResult {
    pub exit_label: ExitCode,
    pub summary_message: String,
    pub manifest_relative_path: String,
    pub manifest: CompareManifest,
}

/// 比较启动前即拦截的失败（例如参数错误、规则冲突、写锁被占等）。
#[derive(Debug, Clone)]
pub struct CompareFailure {
    pub exit_code: ExitCode,
    pub category: ErrorCategory,
    pub summary: String,
    pub detail: Option<String>,
}

/// 执行离线双快照比对，完整落盘运行记录、双快照与差异结果。
pub fn run_snapshot_compare(
    req: &SnapshotCompareRequest,
) -> Result<CompareRunResult, CompareFailure> {
    // 1. 优先级最高：离线双快照模式明确禁用自动约简（退出码 2）
    if req.request_reduce {
        return Err(CompareFailure {
            exit_code: ExitCode::InvalidInput,
            category: ErrorCategory::InvalidInput,
            summary: "离线双快照模式已禁用自动约简（--reduce），仅双版本导入模式支持约简"
                .to_string(),
            detail: Some(
                "offline snapshot_only mode lacks original input & replayable importer".into(),
            ),
        });
    }

    // 2. 路径与项目前置检查（参数错误 -> 退出码 2）
    if !req.left_path.exists() || !req.left_path.is_file() {
        return Err(CompareFailure {
            exit_code: ExitCode::InvalidInput,
            category: ErrorCategory::InvalidInput,
            summary: format!("左侧快照文件不存在: {}", req.left_path.display()),
            detail: None,
        });
    }
    if !req.right_path.exists() || !req.right_path.is_file() {
        return Err(CompareFailure {
            exit_code: ExitCode::InvalidInput,
            category: ErrorCategory::InvalidInput,
            summary: format!("右侧快照文件不存在: {}", req.right_path.display()),
            detail: None,
        });
    }

    let (mut project, meta) = ProjectStore::open(&req.project_dir).map_err(|e| {
        let exit_code = match &e {
            ProjectStoreError::NotAProject(_)
            | ProjectStoreError::UnsupportedSchemaVersion { .. }
            | ProjectStoreError::NotFound(_) => ExitCode::InvalidInput,
            _ => ExitCode::ExecutionError,
        };
        let category = if exit_code == ExitCode::InvalidInput {
            ErrorCategory::InvalidInput
        } else {
            ErrorCategory::ExecutionFailed
        };
        CompareFailure {
            exit_code,
            category,
            summary: format!("打开项目失败: {e}"),
            detail: None,
        }
    })?;
    if meta.mode != ProjectMode::SnapshotOnly {
        return Err(CompareFailure {
            exit_code: ExitCode::InvalidInput,
            category: ErrorCategory::InvalidInput,
            summary: "双导入项目不能使用结果表 compare，请提供原件、种子和两个已登记适配器"
                .to_string(),
            detail: Some("snapshot_only 与 dual_import 互斥".into()),
        });
    }

    // 3. 加载并编译声明式比较契约（契约非法或规则冲突 -> 退出码 2）
    let (contract, compiled, existing_rev) = resolve_contract(
        &project,
        req.contract_path.as_deref(),
        req.profile_id.as_deref(),
        req.profile_revision,
    )?;

    // 4. 申请项目单写锁（已被活跃任务占用 -> 退出码 3）
    let liveness = OsProcessLiveness;
    let lease = acquire_project_write_lock(&mut project, std::process::id(), None, &liveness)
        .map_err(|e| CompareFailure {
            exit_code: ExitCode::ExecutionError,
            category: ErrorCategory::ExecutionFailed,
            summary: format!("获取项目写锁失败: {e}"),
            detail: None,
        })?;

    // 无论后续成败，退出前都释放项目写锁
    let outcome = execute_locked_compare(
        &mut project,
        &meta.project_id,
        &lease,
        req,
        &contract,
        &compiled,
        existing_rev,
    );
    let _ = release_project_write_lock(&mut project, &lease);
    outcome
}

pub(crate) type ResolvedContract = (
    CompareContract,
    CompiledContract,
    Option<(String, u32, String)>,
);

pub(crate) fn resolve_contract(
    project: &ProjectStore,
    contract_path: Option<&Path>,
    profile_id: Option<&str>,
    profile_revision: Option<u32>,
) -> Result<ResolvedContract, CompareFailure> {
    if let Some(cpath) = contract_path {
        if !cpath.exists() || !cpath.is_file() {
            return Err(CompareFailure {
                exit_code: ExitCode::InvalidInput,
                category: ErrorCategory::InvalidInput,
                summary: format!("比较契约文件不存在: {}", cpath.display()),
                detail: None,
            });
        }
        let raw = fs::read_to_string(cpath).map_err(|e| CompareFailure {
            exit_code: ExitCode::InvalidInput,
            category: ErrorCategory::InvalidInput,
            summary: format!("读取比较契约失败: {e}"),
            detail: None,
        })?;
        let contract: CompareContract = serde_json::from_str(&raw).map_err(|e| CompareFailure {
            exit_code: ExitCode::InvalidInput,
            category: ErrorCategory::InvalidInput,
            summary: format!("解析比较契约 JSON 失败: {e}"),
            detail: None,
        })?;
        let compiled = compile_contract(&contract).map_err(|errs| {
            let detail = errs
                .iter()
                .map(|e| format!("{}: {}", e.field_path, e.message))
                .collect::<Vec<_>>()
                .join("; ");
            CompareFailure {
                exit_code: ExitCode::InvalidInput,
                category: ErrorCategory::InvalidInput,
                summary: format!("比较契约存在 {} 处配置冲突", errs.len()),
                detail: Some(detail),
            }
        })?;
        return Ok((contract, compiled, None));
    }

    if let (Some(pid), Some(rev)) = (profile_id, profile_revision) {
        let saved = project
            .get_profile_revision(pid, rev)
            .map_err(|e| CompareFailure {
                exit_code: ExitCode::InvalidInput,
                category: ErrorCategory::InvalidInput,
                summary: format!("读取已冻结规则修订失败: {e}"),
                detail: None,
            })?;
        let contract: CompareContract =
            serde_json::from_str(&saved.config_json).map_err(|e| CompareFailure {
                exit_code: ExitCode::ExecutionError,
                category: ErrorCategory::ExecutionFailed,
                summary: format!("已冻结修订 JSON 损坏: {e}"),
                detail: None,
            })?;
        let compiled = compile_contract(&contract).map_err(|errs| CompareFailure {
            exit_code: ExitCode::ExecutionError,
            category: ErrorCategory::ExecutionFailed,
            summary: format!("已冻结修订编译失败（{} 处错误）", errs.len()),
            detail: None,
        })?;
        return Ok((
            contract,
            compiled,
            Some((saved.profile_id, saved.revision, saved.digest)),
        ));
    }

    Err(CompareFailure {
        exit_code: ExitCode::InvalidInput,
        category: ErrorCategory::InvalidInput,
        summary: "必须提供 `--contract <文件>` 或同时提供 `--profile-id` 与 `--revision`"
            .to_string(),
        detail: None,
    })
}

fn execute_locked_compare(
    project: &mut ProjectStore,
    project_id: &str,
    lease: &crate::project_lock::WriteLockLease,
    req: &SnapshotCompareRequest,
    contract: &CompareContract,
    compiled: &CompiledContract,
    existing_rev: Option<(String, u32, String)>,
) -> Result<CompareRunResult, CompareFailure> {
    // 1. 冻结或复用配置修订
    let (profile_id, profile_revision, profile_digest) = match existing_rev {
        Some(triple) => triple,
        None => {
            let draft = project
                .save_profile_draft(
                    None,
                    "离线双快照比较契约",
                    req.profile_id.as_deref(),
                    None,
                    &compiled.canonical_json,
                    "通过 compare 命令冻结契约修订",
                )
                .map_err(|e| CompareFailure {
                    exit_code: ExitCode::ExecutionError,
                    category: ErrorCategory::ExecutionFailed,
                    summary: format!("保存比较契约草稿失败: {e}"),
                    detail: None,
                })?;
            let rev = project
                .freeze_profile_revision(&draft.draft_id, req.profile_id.as_deref())
                .map_err(|e| CompareFailure {
                    exit_code: ExitCode::ExecutionError,
                    category: ErrorCategory::ExecutionFailed,
                    summary: format!("冻结比较契约修订失败: {e}"),
                    detail: None,
                })?;
            (rev.profile_id, rev.revision, rev.digest)
        }
    };

    // 2. 固定双侧输入副本（空文件允许进入接收阶段以便统一记录单侧执行失败而不产生假缺失）
    let mut input_ids = Vec::new();
    if let Ok(rec) = project.register_input_file(&req.left_path, "text/csv", None, Some("utf-8")) {
        input_ids.push(rec.input_id);
    }
    if let Ok(rec) = project.register_input_file(&req.right_path, "text/csv", None, Some("utf-8")) {
        input_ids.push(rec.input_id);
    }

    // 4. 创建冻结运行并转入 Running
    let frozen_run = project
        .create_frozen_run(
            None,
            ProjectMode::SnapshotOnly,
            &profile_id,
            profile_revision,
            &input_ids,
            None,
            &req.baseline_label,
            &req.candidate_label,
        )
        .map_err(|e| CompareFailure {
            exit_code: ExitCode::ExecutionError,
            category: ErrorCategory::ExecutionFailed,
            summary: format!("创建运行记录失败: {e}"),
            detail: None,
        })?;
    let run_id = frozen_run.run_id.clone();

    transition_run_state(
        project,
        lease,
        &run_id,
        RunStatus::Preflight,
        RunOutcome::NotExecuted,
        None,
    )
    .map_err(|e| CompareFailure {
        exit_code: ExitCode::ExecutionError,
        category: ErrorCategory::ExecutionFailed,
        summary: format!("切换运行至 preflight 失败: {e}"),
        detail: None,
    })?;

    transition_run_state(
        project,
        lease,
        &run_id,
        RunStatus::Running,
        RunOutcome::NotExecuted,
        None,
    )
    .map_err(|e| CompareFailure {
        exit_code: ExitCode::ExecutionError,
        category: ErrorCategory::ExecutionFailed,
        summary: format!("切换运行至 running 失败: {e}"),
        detail: None,
    })?;

    let run_dir = project.root().join("runs").join(&run_id);
    fs::create_dir_all(&run_dir).map_err(|e| CompareFailure {
        exit_code: ExitCode::ExecutionError,
        category: ErrorCategory::ExecutionFailed,
        summary: format!("创建运行目录失败: {e}"),
        detail: None,
    })?;

    let snapshots_db = run_dir.join("snapshots.sqlite");
    let diffs_db = run_dir.join("diffs.sqlite");
    let rel_snapshots_db = format!("runs/{run_id}/snapshots.sqlite");
    let rel_diffs_db = format!("runs/{run_id}/diffs.sqlite");
    let manifest_rel = format!("runs/{run_id}/compare_manifest.json");
    let manifest_abs = run_dir.join("compare_manifest.json");

    let declared_scope = DeclaredCompareScope {
        business_keys: contract.business_keys.clone(),
        total_declared_fields: contract.fields.len(),
        ignored_fields: contract
            .ignored_fields
            .iter()
            .map(|i| i.field.clone())
            .collect(),
        allowed_change_rules: contract.allowed_changes.len(),
        business_assertions: contract.assertions.len(),
    };

    let mut snap_store = SnapshotStore::open(&snapshots_db).map_err(|e| CompareFailure {
        exit_code: ExitCode::ExecutionError,
        category: ErrorCategory::ExecutionFailed,
        summary: format!("打开运行快照库失败: {e}"),
        detail: None,
    })?;

    // 5. 分别接收并原子发布左、右快照；任一侧失败则立即止损，不进入差异归并（杜绝假缺失）
    let mut diagnostics = Vec::new();
    let left_manifest = match ingest_and_publish_side(
        project,
        &mut snap_store,
        &run_id,
        SnapshotSide::Left,
        &req.left_path,
        compiled,
        &req.csv_options,
    ) {
        Ok(m) => Some(m),
        Err(msg) => {
            diagnostics.push(CompareDiagnostic {
                side: "left".to_string(),
                stage: "snapshot_ingest".to_string(),
                code: "LEFT_SNAPSHOT_FAILED".to_string(),
                message: msg,
            });
            None
        }
    };

    let right_manifest = match ingest_and_publish_side(
        project,
        &mut snap_store,
        &run_id,
        SnapshotSide::Right,
        &req.right_path,
        compiled,
        &req.csv_options,
    ) {
        Ok(m) => Some(m),
        Err(msg) => {
            diagnostics.push(CompareDiagnostic {
                side: "right".to_string(),
                stage: "snapshot_ingest".to_string(),
                code: "RIGHT_SNAPSHOT_FAILED".to_string(),
                message: msg,
            });
            None
        }
    };

    if left_manifest.is_none() || right_manifest.is_none() {
        let failed_sides = diagnostics
            .iter()
            .map(|d| format!("{}: {}", d.side, d.message))
            .collect::<Vec<_>>()
            .join(" | ");
        let manifest = CompareManifest {
            protocol: 1,
            run_id: run_id.clone(),
            project_id: project_id.to_string(),
            mode: ProjectMode::SnapshotOnly.as_str().to_string(),
            status: RunStatus::Failed,
            outcome: RunOutcome::Error,
            exit_code: ExitCode::ExecutionError.as_i32(),
            reduction_allowed: false,
            reduction_disabled_reason: Some(
                "离线双快照模式缺少原始输入与可重放导入器，已禁用自动约简".to_string(),
            ),
            profile_id,
            profile_revision,
            profile_digest,
            baseline_label: req.baseline_label.clone(),
            candidate_label: req.candidate_label.clone(),
            declared_scope,
            left_source_kind: SnapshotSourceKind::ExternalExport,
            right_source_kind: SnapshotSourceKind::ExternalExport,
            left_commit_status: CommitStatus::Unverified,
            right_commit_status: CommitStatus::Unverified,
            left_invocation_id: None,
            right_invocation_id: None,
            left_snapshot: left_manifest,
            right_snapshot: right_manifest,
            summary: None,
            total_diff_items: 0,
            snapshots_db_relative_path: Some(rel_snapshots_db),
            diffs_db_relative_path: None,
            diagnostics,
            unexecuted_steps: vec![
                "dual_import_execution".to_string(),
                "snapshot_diff_merge".to_string(),
                "auto_reduction".to_string(),
            ],
            created_at: Utc::now().to_rfc3339(),
        };
        write_compare_manifest_atomic(project, &run_id, &manifest_abs, &manifest_rel, &manifest)?;
        let _ = transition_run_state(
            project,
            lease,
            &run_id,
            RunStatus::Failed,
            RunOutcome::Error,
            Some(&manifest_abs),
        );
        return Ok(CompareRunResult {
            exit_label: ExitCode::ExecutionError,
            summary_message: format!("快照接收失败，已停止比较且未生成假缺失: {failed_sides}"),
            manifest_relative_path: manifest_rel,
            manifest,
        });
    }

    let left_m = left_manifest.unwrap();
    let right_m = right_manifest.unwrap();

    // 6. 两侧快照均合法发布，执行流式归并与差异持久化
    let mut diff_store = DiffStore::open(&diffs_db).map_err(|e| CompareFailure {
        exit_code: ExitCode::ExecutionError,
        category: ErrorCategory::ExecutionFailed,
        summary: format!("打开差异数据库失败: {e}"),
        detail: None,
    })?;

    let stored_diff = diff_store
        .execute_and_persist_from_snapshots(
            &snap_store,
            &run_id,
            &left_m.snapshot_id,
            &right_m.snapshot_id,
            compiled,
        )
        .map_err(|e| CompareFailure {
            exit_code: ExitCode::ExecutionError,
            category: ErrorCategory::ExecutionFailed,
            summary: format!("差异归并或持久化失败: {e}"),
            detail: None,
        })?;

    let exit_label = match stored_diff.outcome {
        RunOutcome::Identical | RunOutcome::AllowedChangesOnly => ExitCode::Ok,
        RunOutcome::UnapprovedDifferences => ExitCode::BusinessFailure,
        RunOutcome::Inconclusive => ExitCode::Incomplete,
        RunOutcome::Error | RunOutcome::NotExecuted => ExitCode::ExecutionError,
    };

    let manifest = CompareManifest {
        protocol: 1,
        run_id: run_id.clone(),
        project_id: project_id.to_string(),
        mode: ProjectMode::SnapshotOnly.as_str().to_string(),
        status: RunStatus::Completed,
        outcome: stored_diff.outcome,
        exit_code: exit_label.as_i32(),
        reduction_allowed: false,
        reduction_disabled_reason: Some(
            "离线双快照模式缺少原始输入与可重放导入器，已禁用自动约简".to_string(),
        ),
        profile_id,
        profile_revision,
        profile_digest,
        baseline_label: req.baseline_label.clone(),
        candidate_label: req.candidate_label.clone(),
        declared_scope,
        left_source_kind: left_m.source_kind,
        right_source_kind: right_m.source_kind,
        left_commit_status: left_m.commit_status,
        right_commit_status: right_m.commit_status,
        left_invocation_id: None,
        right_invocation_id: None,
        left_snapshot: Some(left_m),
        right_snapshot: Some(right_m),
        summary: Some(stored_diff.summary.clone()),
        total_diff_items: stored_diff.total_diff_items,
        snapshots_db_relative_path: Some(rel_snapshots_db),
        diffs_db_relative_path: Some(rel_diffs_db),
        diagnostics,
        unexecuted_steps: vec![
            "dual_import_execution".to_string(),
            "auto_reduction".to_string(),
        ],
        created_at: Utc::now().to_rfc3339(),
    };

    transition_run_state(
        project,
        lease,
        &run_id,
        RunStatus::Publishing,
        RunOutcome::NotExecuted,
        None,
    )
    .map_err(|e| CompareFailure {
        exit_code: ExitCode::ExecutionError,
        category: ErrorCategory::ExecutionFailed,
        summary: format!("切换运行至 publishing 失败: {e}"),
        detail: None,
    })?;

    write_compare_manifest_atomic(project, &run_id, &manifest_abs, &manifest_rel, &manifest)?;
    transition_run_state(
        project,
        lease,
        &run_id,
        RunStatus::Completed,
        stored_diff.outcome,
        Some(&manifest_abs),
    )
    .map_err(|e| CompareFailure {
        exit_code: ExitCode::ExecutionError,
        category: ErrorCategory::ExecutionFailed,
        summary: format!("更新运行完成状态失败: {e}"),
        detail: None,
    })?;

    let summary_message = format!(
        "双快照比较完成（run_id={}）：结论={:?}，一致={}，修改键={}（{}项字段），缺失={}，新增={}，歧义组={}，无效键={}/{}，独立违规={}/{}",
        run_id,
        stored_diff.outcome,
        stored_diff.summary.identical_keys,
        stored_diff.summary.modified_keys,
        stored_diff.summary.modified_fields,
        stored_diff.summary.missing_keys,
        stored_diff.summary.added_keys,
        stored_diff.summary.ambiguous_groups,
        stored_diff.summary.left_invalid_key_rows,
        stored_diff.summary.right_invalid_key_rows,
        stored_diff.summary.left_blocking_assertion_failures,
        stored_diff.summary.right_blocking_assertion_failures,
    );

    Ok(CompareRunResult {
        exit_label,
        summary_message,
        manifest_relative_path: manifest_rel,
        manifest,
    })
}

fn ingest_and_publish_side(
    project: &ProjectStore,
    snap_store: &mut SnapshotStore,
    run_id: &str,
    side: SnapshotSide,
    file_path: &Path,
    compiled: &CompiledContract,
    csv_options: &CsvReadOptions,
) -> Result<PublishedSnapshotManifest, String> {
    let summary = snap_store
        .ingest_external_file(side, file_path, compiled, csv_options, None)
        .map_err(|e| e.to_string())?;
    publish_staged_snapshot(project, snap_store, run_id, &summary.snapshot_id, None)
        .map_err(|e| e.to_string())
}

pub(crate) fn write_compare_manifest_atomic(
    project: &ProjectStore,
    run_id: &str,
    manifest_abs: &Path,
    manifest_rel: &str,
    manifest: &CompareManifest,
) -> Result<(), CompareFailure> {
    ensure_artifacts_table(project).map_err(|e| CompareFailure {
        exit_code: ExitCode::ExecutionError,
        category: ErrorCategory::ExecutionFailed,
        summary: format!("初始化制品索引表失败: {e}"),
        detail: None,
    })?;
    let tmp = manifest_abs.with_extension("json.tmp");
    let bytes = serde_json::to_vec_pretty(manifest).map_err(|e| CompareFailure {
        exit_code: ExitCode::ExecutionError,
        category: ErrorCategory::ExecutionFailed,
        summary: format!("序列化比较清单失败: {e}"),
        detail: None,
    })?;
    {
        let mut f = File::create(&tmp).map_err(|e| CompareFailure {
            exit_code: ExitCode::ExecutionError,
            category: ErrorCategory::ExecutionFailed,
            summary: format!("创建暂存清单失败: {e}"),
            detail: None,
        })?;
        f.write_all(&bytes)
            .and_then(|()| f.sync_all())
            .map_err(|e| CompareFailure {
                exit_code: ExitCode::ExecutionError,
                category: ErrorCategory::ExecutionFailed,
                summary: format!("写入暂存清单失败: {e}"),
                detail: None,
            })?;
    }
    fs::rename(&tmp, manifest_abs).map_err(|e| CompareFailure {
        exit_code: ExitCode::ExecutionError,
        category: ErrorCategory::ExecutionFailed,
        summary: format!("原子发布比较清单失败: {e}"),
        detail: None,
    })?;

    let digest = sha256_file_prefixed(manifest_abs).map_err(|e| CompareFailure {
        exit_code: ExitCode::ExecutionError,
        category: ErrorCategory::ExecutionFailed,
        summary: format!("计算清单摘要失败: {e}"),
        detail: None,
    })?;
    let size_bytes = fs::metadata(manifest_abs).map(|m| m.len()).unwrap_or(0);
    let artifact_id = format!("art_{run_id}_compare_manifest");
    project
        .connection()
        .execute(
            "INSERT OR IGNORE INTO artifacts (
                artifact_id, run_id, artifact_type, relative_path, size_bytes, digest, created_at
             ) VALUES (?1, ?2, 'compare_manifest', ?3, ?4, ?5, ?6)",
            params![
                artifact_id,
                run_id,
                manifest_rel,
                size_bytes as i64,
                digest,
                manifest.created_at,
            ],
        )
        .map_err(|e| CompareFailure {
            exit_code: ExitCode::ExecutionError,
            category: ErrorCategory::ExecutionFailed,
            summary: format!("登记比较清单制品失败: {e}"),
            detail: None,
        })?;

    Ok(())
}
