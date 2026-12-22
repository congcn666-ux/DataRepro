//! 双版本导入比较编排（D3-08）。两边提交均有效才进入 F08。
use crate::adapter_process::{run_with_cancel, ProcessLimits};
use crate::adapter_registry::{AdapterRef, AdapterRegistry};
use crate::commit_accept::{accept_invocation_commit, publish_accepted_commit};
use crate::compare_service::{
    resolve_contract, write_compare_manifest_atomic, CompareDiagnostic, CompareFailure,
    CompareManifest, CompareRunResult, DeclaredCompareScope,
};
use crate::diff_store::DiffStore;
use crate::invocation::FrozenInputs;
use crate::project_lock::{
    acquire_project_write_lock, release_project_write_lock, transition_run_state, OsProcessLiveness,
};
use crate::project_store::{ProjectStore, ProjectStoreError};
use crate::run_control::{cancel_marker, cancel_requested, consume_cancel_marker};
use crate::snapshot_store::{SnapshotSide, SnapshotStore};
use chrono::{Duration, Utc};
use datarepro_core::contract::AdapterDiagnostics;
use datarepro_core::contract::{CommitStatus, ErrorCategory, SnapshotSourceKind};
use datarepro_core::lifecycle::{RunOutcome, RunStatus};
use datarepro_core::project::ProjectMode;
use datarepro_core::rules::CompiledContract;
use datarepro_core::ExitCode;
use std::{
    fs,
    path::{Path, PathBuf},
};

const RANDOM_SEED: u64 = 20_261_221;

#[derive(Debug, Clone)]
pub struct DualImportCompareRequest {
    pub project_dir: PathBuf,
    pub input_path: PathBuf,
    pub seed_path: PathBuf,
    pub left_adapter: AdapterRef,
    pub right_adapter: AdapterRef,
    pub contract_path: Option<PathBuf>,
    pub profile_id: Option<String>,
    pub profile_revision: Option<u32>,
    pub baseline_label: String,
    pub candidate_label: String,
    pub request_reduce: bool,
    pub timeout_ms: u64,
}

pub fn run_dual_import_compare(
    req: &DualImportCompareRequest,
) -> Result<CompareRunResult, CompareFailure> {
    if req.request_reduce {
        return Err(CompareFailure {
            exit_code: ExitCode::InvalidInput,
            category: ErrorCategory::InvalidInput,
            summary: "自动约简尚未在当前版本开放（计划于 D4-11 接入）".into(),
            detail: Some("dual_import compare 先完成提交与差异，约简入口待 D4-11".into()),
        });
    }
    if !req.input_path.is_file() {
        return Err(invalid(format!(
            "原始输入文件不存在: {}",
            req.input_path.display()
        )));
    }
    if !req.seed_path.is_file() {
        return Err(invalid(format!(
            "种子文件不存在: {}",
            req.seed_path.display()
        )));
    }

    let (mut project, meta) = ProjectStore::open(&req.project_dir).map_err(open_failure)?;
    if meta.mode != ProjectMode::DualImport {
        return Err(CompareFailure {
            exit_code: ExitCode::InvalidInput,
            category: ErrorCategory::InvalidInput,
            summary: "快照项目不能执行双导入 compare，请改用两份结果表".into(),
            detail: Some("snapshot_only 与 dual_import 互斥".into()),
        });
    }

    let left_reg = AdapterRegistry::resolve_user(&req.left_adapter)
        .map_err(|e| invalid(format!("左侧适配器引用无效: {e}")))?;
    let right_reg = AdapterRegistry::resolve_user(&req.right_adapter)
        .map_err(|e| invalid(format!("右侧适配器引用无效: {e}")))?;
    let reset_ready =
        left_reg.registration.spec.supports_reset && right_reg.registration.spec.supports_reset;

    let (contract, compiled, existing_rev) = resolve_contract(
        &project,
        req.contract_path.as_deref(),
        req.profile_id.as_deref(),
        req.profile_revision,
    )?;

    let liveness = OsProcessLiveness;
    let lease = acquire_project_write_lock(&mut project, std::process::id(), None, &liveness)
        .map_err(|e| exec(format!("获取项目写锁失败: {e}")))?;
    let outcome = execute_locked(
        &mut project,
        &meta.project_id,
        &lease,
        req,
        &contract,
        &compiled,
        existing_rev,
        reset_ready,
    );
    let _ = release_project_write_lock(&mut project, &lease);
    outcome
}

#[allow(clippy::too_many_arguments)]
fn execute_locked(
    project: &mut ProjectStore,
    project_id: &str,
    lease: &crate::project_lock::WriteLockLease,
    req: &DualImportCompareRequest,
    contract: &datarepro_core::rules::CompareContract,
    compiled: &CompiledContract,
    existing_rev: Option<(String, u32, String)>,
    reset_ready: bool,
) -> Result<CompareRunResult, CompareFailure> {
    let (profile_id, profile_revision, profile_digest) = match existing_rev {
        Some(triple) => triple,
        None => {
            let draft = project
                .save_profile_draft(
                    None,
                    "双导入比较契约",
                    req.profile_id.as_deref(),
                    None,
                    &compiled.canonical_json,
                    "通过 compare 命令冻结契约修订",
                )
                .map_err(|e| exec(format!("保存比较契约草稿失败: {e}")))?;
            let rev = project
                .freeze_profile_revision(&draft.draft_id, req.profile_id.as_deref())
                .map_err(|e| exec(format!("冻结比较契约修订失败: {e}")))?;
            (rev.profile_id, rev.revision, rev.digest)
        }
    };

    let media = if req
        .input_path
        .extension()
        .and_then(|v| v.to_str())
        .is_some_and(|s| s.eq_ignore_ascii_case("xlsx"))
    {
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
    } else {
        "text/csv"
    };
    let input_rec = project
        .register_input_file(&req.input_path, media, None, Some("utf-8"))
        .map_err(|e| exec(format!("固定原始输入失败: {e}")))?;
    let frozen = FrozenInputs::freeze(&req.input_path, &req.seed_path)
        .map_err(|e| invalid(format!("冻结原件与种子失败: {e}")))?;

    let frozen_run = project
        .create_frozen_run(
            None,
            ProjectMode::DualImport,
            &profile_id,
            profile_revision,
            &[input_rec.input_id],
            Some(frozen.seed_digest()),
            &req.baseline_label,
            &req.candidate_label,
        )
        .map_err(|e| exec(format!("创建运行记录失败: {e}")))?;
    let run_id = frozen_run.run_id.clone();

    transition_run_state(
        project,
        lease,
        &run_id,
        RunStatus::Preflight,
        RunOutcome::NotExecuted,
        None,
    )
    .map_err(|e| exec(format!("切换运行至 preflight 失败: {e}")))?;
    transition_run_state(
        project,
        lease,
        &run_id,
        RunStatus::Running,
        RunOutcome::NotExecuted,
        None,
    )
    .map_err(|e| exec(format!("切换运行至 running 失败: {e}")))?;

    let run_dir = project.root().join("runs").join(&run_id);
    fs::create_dir_all(&run_dir).map_err(|e| exec(format!("创建运行目录失败: {e}")))?;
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

    let mut snap_store =
        SnapshotStore::open(&snapshots_db).map_err(|e| exec(format!("打开运行快照库失败: {e}")))?;

    let mut diagnostics = Vec::new();
    let timeout_ms = req.timeout_ms;
    let mut cancelled = cancel_requested(project.root(), &run_id);
    let mut timed_out = false;
    let left = if cancelled {
        Err(SideStop::Cancelled("运行在左侧导入前被取消".into()))
    } else {
        run_side(
            project,
            &mut snap_store,
            &run_id,
            SnapshotSide::Left,
            "left",
            &frozen,
            &req.left_adapter,
            compiled,
            &profile_id,
            timeout_ms,
        )
    };
    if matches!(left, Err(SideStop::Cancelled(_))) {
        cancelled = true;
    }
    if matches!(left, Err(SideStop::Timeout(_))) {
        timed_out = true;
    }
    let right = if cancelled || cancel_requested(project.root(), &run_id) {
        cancelled = true;
        Err(SideStop::Cancelled("运行在右侧导入前被取消".into()))
    } else {
        run_side(
            project,
            &mut snap_store,
            &run_id,
            SnapshotSide::Right,
            "right",
            &frozen,
            &req.right_adapter,
            compiled,
            &profile_id,
            timeout_ms,
        )
    };
    if matches!(right, Err(SideStop::Cancelled(_))) {
        cancelled = true;
    }
    if matches!(right, Err(SideStop::Timeout(_))) {
        timed_out = true;
    }

    let (left_id, left_manifest) = take_side("left", left, &mut diagnostics);
    let (right_id, right_manifest) = take_side("right", right, &mut diagnostics);

    let reduction_reason = if reset_ready {
        None
    } else {
        Some("适配器未声明可重置，缺少重放能力，已禁用自动约简".into())
    };

    if cancelled {
        let _ = consume_cancel_marker(project.root(), &run_id);
        return finish_stopped(
            project,
            lease,
            project_id,
            req,
            &run_id,
            manifest_abs,
            manifest_rel,
            rel_snapshots_db,
            profile_id,
            profile_revision,
            profile_digest,
            declared_scope,
            reset_ready,
            reduction_reason,
            left_id,
            right_id,
            left_manifest,
            right_manifest,
            diagnostics,
            RunStatus::Cancelled,
            RunOutcome::NotExecuted,
            ExitCode::Incomplete,
            "运行已取消，已停止比较且未生成假缺失",
        );
    }

    if left_manifest.is_none() || right_manifest.is_none() {
        let failed_sides = diagnostics
            .iter()
            .map(|d| format!("{}: {}", d.side, d.message))
            .collect::<Vec<_>>()
            .join(" | ");
        let (status, outcome, exit_code, summary_prefix) = if timed_out {
            (
                RunStatus::Failed,
                RunOutcome::Inconclusive,
                ExitCode::Incomplete,
                "导入超时，已停止比较且未生成假缺失",
            )
        } else {
            (
                RunStatus::Failed,
                RunOutcome::Error,
                ExitCode::ExecutionError,
                "导入失败，已停止比较且未生成假缺失",
            )
        };
        let manifest = CompareManifest {
            protocol: 1,
            run_id: run_id.clone(),
            project_id: project_id.to_string(),
            mode: ProjectMode::DualImport.as_str().to_string(),
            status,
            outcome,
            exit_code: exit_code.as_i32(),
            reduction_allowed: false,
            reduction_disabled_reason: Some(
                reduction_reason.unwrap_or_else(|| "导入未完成，已禁用自动约简".into()),
            ),
            profile_id,
            profile_revision,
            profile_digest,
            baseline_label: req.baseline_label.clone(),
            candidate_label: req.candidate_label.clone(),
            declared_scope,
            left_source_kind: SnapshotSourceKind::CommittedImport,
            right_source_kind: SnapshotSourceKind::CommittedImport,
            left_commit_status: if left_manifest.is_some() {
                CommitStatus::Committed
            } else {
                CommitStatus::Unverified
            },
            right_commit_status: if right_manifest.is_some() {
                CommitStatus::Committed
            } else {
                CommitStatus::Unverified
            },
            left_invocation_id: left_id,
            right_invocation_id: right_id,
            left_snapshot: left_manifest,
            right_snapshot: right_manifest,
            summary: None,
            total_diff_items: 0,
            snapshots_db_relative_path: Some(rel_snapshots_db),
            diffs_db_relative_path: None,
            diagnostics,
            unexecuted_steps: vec!["snapshot_diff_merge".into(), "auto_reduction".into()],
            created_at: Utc::now().to_rfc3339(),
        };
        write_compare_manifest_atomic(project, &run_id, &manifest_abs, &manifest_rel, &manifest)?;
        let _ = transition_run_state(
            project,
            lease,
            &run_id,
            status,
            outcome,
            Some(&manifest_abs),
        );
        return Ok(CompareRunResult {
            exit_label: exit_code,
            summary_message: format!("{summary_prefix}: {failed_sides}"),
            manifest_relative_path: manifest_rel,
            manifest,
        });
    }

    let left_m = left_manifest.unwrap();
    let right_m = right_manifest.unwrap();
    let mut diff_store =
        DiffStore::open(&diffs_db).map_err(|e| exec(format!("打开差异数据库失败: {e}")))?;
    let stored_diff = diff_store
        .execute_and_persist_from_snapshots(
            &snap_store,
            &run_id,
            &left_m.snapshot_id,
            &right_m.snapshot_id,
            compiled,
        )
        .map_err(|e| exec(format!("差异归并或持久化失败: {e}")))?;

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
        mode: ProjectMode::DualImport.as_str().to_string(),
        status: RunStatus::Completed,
        outcome: stored_diff.outcome,
        exit_code: exit_label.as_i32(),
        reduction_allowed: reset_ready,
        reduction_disabled_reason: reduction_reason,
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
        left_invocation_id: left_id,
        right_invocation_id: right_id,
        left_snapshot: Some(left_m),
        right_snapshot: Some(right_m),
        summary: Some(stored_diff.summary.clone()),
        total_diff_items: stored_diff.total_diff_items,
        snapshots_db_relative_path: Some(rel_snapshots_db),
        diffs_db_relative_path: Some(rel_diffs_db),
        diagnostics,
        unexecuted_steps: vec!["auto_reduction".into()],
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
    .map_err(|e| exec(format!("切换运行至 publishing 失败: {e}")))?;
    write_compare_manifest_atomic(project, &run_id, &manifest_abs, &manifest_rel, &manifest)?;
    transition_run_state(
        project,
        lease,
        &run_id,
        RunStatus::Completed,
        stored_diff.outcome,
        Some(&manifest_abs),
    )
    .map_err(|e| exec(format!("更新运行完成状态失败: {e}")))?;

    Ok(CompareRunResult {
        exit_label,
        summary_message: format!(
            "双导入比较完成（run_id={}）：结论={:?}，一致={}，修改键={}，缺失={}，新增={}",
            run_id,
            stored_diff.outcome,
            stored_diff.summary.identical_keys,
            stored_diff.summary.modified_keys,
            stored_diff.summary.missing_keys,
            stored_diff.summary.added_keys,
        ),
        manifest_relative_path: manifest_rel,
        manifest,
    })
}

#[allow(clippy::too_many_arguments)]
fn run_side(
    project: &ProjectStore,
    snap_store: &mut SnapshotStore,
    run_id: &str,
    side: SnapshotSide,
    label: &str,
    frozen: &FrozenInputs,
    adapter: &AdapterRef,
    compiled: &CompiledContract,
    profile_id: &str,
    timeout_ms: u64,
) -> Result<
    (
        Option<String>,
        Option<crate::artifact_publish::PublishedSnapshotManifest>,
    ),
    SideStop,
> {
    let workspace = frozen
        .prepare(
            project.root(),
            profile_id,
            Utc::now() + Duration::milliseconds(timeout_ms as i64 + 2_000),
        )
        .map_err(|e| SideStop::Failed(format!("{label} 准备工作区失败: {e}")))?;
    let invocation_id = workspace.request().invocation_id.clone();
    let limits = ProcessLimits {
        timeout: std::time::Duration::from_millis(timeout_ms),
        grace: ProcessLimits::default().grace,
    };
    let marker = cancel_marker(project.root(), run_id);
    let process = run_with_cancel(
        &workspace,
        adapter,
        RANDOM_SEED,
        &Default::default(),
        limits,
        Some(&marker),
    )
    .map_err(|e| SideStop::Failed(format!("{label} 启动失败: {e}")))?;
    if process
        .failure
        .as_ref()
        .is_some_and(|d: &AdapterDiagnostics| d.category == ErrorCategory::Cancelled)
        || cancel_requested(project.root(), run_id)
    {
        return Err(SideStop::Cancelled(format!("{label} 导入已取消")));
    }
    if process
        .failure
        .as_ref()
        .is_some_and(|d| d.category == ErrorCategory::Timeout)
    {
        return Err(SideStop::Timeout(format!("{label} 导入超时")));
    }
    let accepted = accept_invocation_commit(&workspace, &process, adapter)
        .map_err(|e| SideStop::Failed(format!("{label} 提交验收失败: {e}")))?;
    let published = publish_accepted_commit(project, snap_store, run_id, side, &accepted, compiled)
        .map_err(|e| SideStop::Failed(format!("{label} 快照发布失败: {e}")))?;
    Ok((Some(invocation_id), Some(published)))
}

enum SideStop {
    Failed(String),
    Timeout(String),
    Cancelled(String),
}

fn take_side(
    label: &str,
    result: Result<
        (
            Option<String>,
            Option<crate::artifact_publish::PublishedSnapshotManifest>,
        ),
        SideStop,
    >,
    diagnostics: &mut Vec<CompareDiagnostic>,
) -> (
    Option<String>,
    Option<crate::artifact_publish::PublishedSnapshotManifest>,
) {
    match result {
        Ok(v) => v,
        Err(SideStop::Failed(msg)) => {
            diagnostics.push(diag(
                label,
                &format!("{}_IMPORT_FAILED", label.to_uppercase()),
                msg,
            ));
            (None, None)
        }
        Err(SideStop::Timeout(msg)) => {
            diagnostics.push(diag(
                label,
                &format!("{}_IMPORT_TIMEOUT", label.to_uppercase()),
                msg,
            ));
            (None, None)
        }
        Err(SideStop::Cancelled(msg)) => {
            diagnostics.push(diag(
                label,
                &format!("{}_IMPORT_CANCELLED", label.to_uppercase()),
                msg,
            ));
            (None, None)
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn finish_stopped(
    project: &mut ProjectStore,
    lease: &crate::project_lock::WriteLockLease,
    project_id: &str,
    req: &DualImportCompareRequest,
    run_id: &str,
    manifest_abs: PathBuf,
    manifest_rel: String,
    rel_snapshots_db: String,
    profile_id: String,
    profile_revision: u32,
    profile_digest: String,
    declared_scope: DeclaredCompareScope,
    reset_ready: bool,
    reduction_reason: Option<String>,
    left_id: Option<String>,
    right_id: Option<String>,
    left_manifest: Option<crate::artifact_publish::PublishedSnapshotManifest>,
    right_manifest: Option<crate::artifact_publish::PublishedSnapshotManifest>,
    diagnostics: Vec<CompareDiagnostic>,
    status: RunStatus,
    outcome: RunOutcome,
    exit_code: ExitCode,
    summary_prefix: &str,
) -> Result<CompareRunResult, CompareFailure> {
    let failed_sides = diagnostics
        .iter()
        .map(|d| format!("{}: {}", d.side, d.message))
        .collect::<Vec<_>>()
        .join(" | ");
    let mut unexecuted = Vec::new();
    if left_manifest.is_none() {
        unexecuted.push("left_import".into());
    }
    if right_manifest.is_none() {
        unexecuted.push("right_import".into());
    }
    unexecuted.push("snapshot_diff_merge".into());
    unexecuted.push("auto_reduction".into());
    let manifest = CompareManifest {
        protocol: 1,
        run_id: run_id.to_string(),
        project_id: project_id.to_string(),
        mode: ProjectMode::DualImport.as_str().to_string(),
        status,
        outcome,
        exit_code: exit_code.as_i32(),
        reduction_allowed: false,
        reduction_disabled_reason: Some(
            reduction_reason.unwrap_or_else(|| "导入未完成，已禁用自动约简".into()),
        ),
        profile_id,
        profile_revision,
        profile_digest,
        baseline_label: req.baseline_label.clone(),
        candidate_label: req.candidate_label.clone(),
        declared_scope,
        left_source_kind: SnapshotSourceKind::CommittedImport,
        right_source_kind: SnapshotSourceKind::CommittedImport,
        left_commit_status: if left_manifest.is_some() {
            CommitStatus::Committed
        } else {
            CommitStatus::Unverified
        },
        right_commit_status: if right_manifest.is_some() {
            CommitStatus::Committed
        } else {
            CommitStatus::Unverified
        },
        left_invocation_id: left_id,
        right_invocation_id: right_id,
        left_snapshot: left_manifest,
        right_snapshot: right_manifest,
        summary: None,
        total_diff_items: 0,
        snapshots_db_relative_path: Some(rel_snapshots_db),
        diffs_db_relative_path: None,
        diagnostics,
        unexecuted_steps: unexecuted,
        created_at: Utc::now().to_rfc3339(),
    };
    write_compare_manifest_atomic(project, run_id, &manifest_abs, &manifest_rel, &manifest)?;
    if status == RunStatus::Cancelled {
        let _ = transition_run_state(
            project,
            lease,
            run_id,
            RunStatus::Cancelling,
            RunOutcome::NotExecuted,
            None,
        );
    }
    let _ = transition_run_state(project, lease, run_id, status, outcome, Some(&manifest_abs));
    let _ = reset_ready;
    Ok(CompareRunResult {
        exit_label: exit_code,
        summary_message: format!("{summary_prefix}: {failed_sides}"),
        manifest_relative_path: manifest_rel,
        manifest,
    })
}

fn diag(side: &str, code: &str, message: String) -> CompareDiagnostic {
    CompareDiagnostic {
        side: side.into(),
        stage: "dual_import".into(),
        code: code.into(),
        message,
    }
}

fn invalid(summary: String) -> CompareFailure {
    CompareFailure {
        exit_code: ExitCode::InvalidInput,
        category: ErrorCategory::InvalidInput,
        summary,
        detail: None,
    }
}

fn exec(summary: String) -> CompareFailure {
    CompareFailure {
        exit_code: ExitCode::ExecutionError,
        category: ErrorCategory::ExecutionFailed,
        summary,
        detail: None,
    }
}

fn open_failure(e: ProjectStoreError) -> CompareFailure {
    let exit_code = match &e {
        ProjectStoreError::NotAProject(_)
        | ProjectStoreError::UnsupportedSchemaVersion { .. }
        | ProjectStoreError::NotFound(_) => ExitCode::InvalidInput,
        _ => ExitCode::ExecutionError,
    };
    CompareFailure {
        exit_code,
        category: if exit_code == ExitCode::InvalidInput {
            ErrorCategory::InvalidInput
        } else {
            ErrorCategory::ExecutionFailed
        },
        summary: format!("打开项目失败: {e}"),
        detail: None,
    }
}

pub fn load_adapter_ref(path: &Path) -> Result<AdapterRef, CompareFailure> {
    let raw = fs::read(path).map_err(|e| invalid(format!("读取适配器引用失败: {e}")))?;
    serde_json::from_slice(&raw)
        .map_err(|_| invalid("适配器引用仅接受 alias、revision、fingerprint".into()))
}
