//! 项目级单写锁、任务状态落盘迁移与崩溃恢复（D1-03）。
//!
//! 关键约束（对齐 docs/03.md 与 F01）：
//! - 通过 SQLite `BEGIN IMMEDIATE` + `project_lock(slot=1)` 实现跨连接/跨进程单写互斥；
//! - 活跃锁禁止仅凭锁时间戳年龄强制夺取，必须核对进程存活状态；
//! - 锁冲突时允许其他入口以只读方式打开项目并查看历史；
//! - 崩溃恢复先核对所有者进程与完成清单，有完整合法清单则完成，否则标为 `interrupted`。

use std::fs;
use std::path::Path;

use chrono::Utc;
use datarepro_core::contract::{manifest_is_acceptable_for_compare, parse_and_validate_manifest};
use datarepro_core::lifecycle::{validate_transition, LifecycleError, RunOutcome, RunStatus};
use rusqlite::{params, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::project_store::{ProjectStore, ProjectStoreError};

/// 进程存活探测抽象（便于生产使用 OS 探测，单测精准模拟活/死进程）。
pub trait ProcessLiveness {
    fn is_process_alive(&self, pid: u32) -> bool;
}

/// 操作系统原生进程存活探测器。
#[derive(Debug, Default, Clone, Copy)]
pub struct OsProcessLiveness;

impl ProcessLiveness for OsProcessLiveness {
    fn is_process_alive(&self, pid: u32) -> bool {
        if pid == 0 {
            return false;
        }
        if pid == std::process::id() {
            return true;
        }
        os_pid_is_alive(pid)
    }
}

#[cfg(windows)]
fn os_pid_is_alive(pid: u32) -> bool {
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const STILL_ACTIVE: u32 = 259;

    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(
            desired_access: u32,
            inherit_handle: i32,
            process_id: u32,
        ) -> *mut core::ffi::c_void;
        fn GetExitCodeProcess(process: *mut core::ffi::c_void, exit_code: *mut u32) -> i32;
        fn CloseHandle(handle: *mut core::ffi::c_void) -> i32;
    }

    // SAFETY: 标准 Win32 只读进程查询接口，句柄非空时立即关闭。
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return false;
        }
        let mut exit_code: u32 = 0;
        let ok = GetExitCodeProcess(handle, &mut exit_code);
        CloseHandle(handle);
        ok != 0 && exit_code == STILL_ACTIVE
    }
}

#[cfg(not(windows))]
fn os_pid_is_alive(pid: u32) -> bool {
    std::path::Path::new(&format!("/proc/{pid}")).exists()
}

/// 当前项目写锁持有者信息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectLockInfo {
    pub owner_token: String,
    pub owner_pid: u32,
    pub run_id: Option<String>,
    pub acquired_at: String,
    pub heartbeat_at: String,
}

/// 崩溃恢复汇总报告。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryReport {
    pub cleared_stale_lock: bool,
    pub recovered_completed_runs: Vec<String>,
    pub marked_interrupted_runs: Vec<String>,
    pub active_lock_preserved: Option<ProjectLockInfo>,
}

/// 运行协调与锁错误。
#[derive(Debug, Error)]
pub enum CoordinatorError {
    #[error("项目正被其他活动任务写入（pid={owner_pid}, run_id={run_id:?}, token={owner_token}），请只读打开或稍后重试")]
    ProjectLocked {
        owner_token: String,
        owner_pid: u32,
        run_id: Option<String>,
        heartbeat_at: String,
    },
    #[error("写锁所有权不匹配：当前操作无权修改或释放该锁")]
    LockOwnershipMismatch,
    #[error("运行状态机违规: {0}")]
    Lifecycle(#[from] LifecycleError),
    #[error("存储错误: {0}")]
    Store(#[from] ProjectStoreError),
    #[error("SQLite 错误: {0}")]
    Sqlite(#[from] rusqlite::Error),
}

/// 已获得的项目写锁令牌（显式释放或在需要时手动释放）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WriteLockLease {
    pub owner_token: String,
    pub owner_pid: u32,
    pub run_id: Option<String>,
}

/// 尝试以指定 PID 申请项目级单写锁。
///
/// 关键保护：即使已有锁的 `heartbeat_at` 很古老，只要 `liveness.is_process_alive(owner_pid)` 为 true，
/// 绝不按锁年龄强行夺取，直接返回 `CoordinatorError::ProjectLocked`。
pub fn acquire_project_write_lock(
    store: &mut ProjectStore,
    owner_pid: u32,
    run_id: Option<&str>,
    liveness: &dyn ProcessLiveness,
) -> Result<WriteLockLease, CoordinatorError> {
    let tx = store
        .connection_mut()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;

    let existing: Option<ProjectLockInfo> = tx
        .query_row(
            "SELECT owner_token, owner_pid, run_id, acquired_at, heartbeat_at FROM project_lock WHERE slot = 1",
            [],
            |r| {
                Ok(ProjectLockInfo {
                    owner_token: r.get(0)?,
                    owner_pid: r.get::<_, i64>(1)? as u32,
                    run_id: r.get(2)?,
                    acquired_at: r.get(3)?,
                    heartbeat_at: r.get(4)?,
                })
            },
        )
        .optional()?;

    if let Some(lock) = existing {
        if liveness.is_process_alive(lock.owner_pid) {
            return Err(CoordinatorError::ProjectLocked {
                owner_token: lock.owner_token,
                owner_pid: lock.owner_pid,
                run_id: lock.run_id,
                heartbeat_at: lock.heartbeat_at,
            });
        }
        // 原持有进程已确认死亡，允许清理失效锁后重新获取
        tx.execute("DELETE FROM project_lock WHERE slot = 1", [])?;
    }

    let owner_token = format!("lck_{}", Uuid::new_v4().simple());
    let now = Utc::now().to_rfc3339();
    tx.execute(
        "INSERT INTO project_lock (slot, owner_token, owner_pid, run_id, acquired_at, heartbeat_at)
         VALUES (1, ?1, ?2, ?3, ?4, ?4)",
        params![owner_token, i64::from(owner_pid), run_id, now],
    )?;

    if let Some(rid) = run_id {
        tx.execute(
            "UPDATE runs SET owner_pid = ?2, owner_token = ?3, heartbeat_at = ?4, updated_at = ?4
             WHERE run_id = ?1",
            params![rid, i64::from(owner_pid), owner_token, now],
        )?;
    }

    tx.commit()?;
    Ok(WriteLockLease {
        owner_token,
        owner_pid,
        run_id: run_id.map(str::to_string),
    })
}

/// 查询当前写锁信息（纯只读，任何入口在锁冲突时均可调用）。
pub fn current_project_lock(
    store: &ProjectStore,
) -> Result<Option<ProjectLockInfo>, CoordinatorError> {
    let lock = store
        .connection()
        .query_row(
            "SELECT owner_token, owner_pid, run_id, acquired_at, heartbeat_at FROM project_lock WHERE slot = 1",
            [],
            |r| {
                Ok(ProjectLockInfo {
                    owner_token: r.get(0)?,
                    owner_pid: r.get::<_, i64>(1)? as u32,
                    run_id: r.get(2)?,
                    acquired_at: r.get(3)?,
                    heartbeat_at: r.get(4)?,
                })
            },
        )
        .optional()?;
    Ok(lock)
}

/// 刷新活动写锁与对应运行的心跳时间。
pub fn refresh_lock_heartbeat(
    store: &mut ProjectStore,
    lease: &WriteLockLease,
) -> Result<(), CoordinatorError> {
    let now = Utc::now().to_rfc3339();
    let updated = store.connection().execute(
        "UPDATE project_lock SET heartbeat_at = ?2 WHERE slot = 1 AND owner_token = ?1",
        params![lease.owner_token, now],
    )?;
    if updated == 0 {
        return Err(CoordinatorError::LockOwnershipMismatch);
    }
    if let Some(ref rid) = lease.run_id {
        store.connection().execute(
            "UPDATE runs SET heartbeat_at = ?2, updated_at = ?2 WHERE run_id = ?1 AND owner_token = ?3",
            params![rid, now, lease.owner_token],
        )?;
    }
    Ok(())
}

/// 释放项目写锁（仅持有匹配 `owner_token` 的所有者可释放）。
pub fn release_project_write_lock(
    store: &mut ProjectStore,
    lease: &WriteLockLease,
) -> Result<(), CoordinatorError> {
    let deleted = store.connection().execute(
        "DELETE FROM project_lock WHERE slot = 1 AND owner_token = ?1",
        params![lease.owner_token],
    )?;
    if deleted == 0 {
        return Err(CoordinatorError::LockOwnershipMismatch);
    }
    Ok(())
}

/// 在持锁前提下执行一次带严格状态机校验的运行状态与业务结论落盘迁移。
pub fn transition_run_state(
    store: &mut ProjectStore,
    lease: &WriteLockLease,
    run_id: &str,
    target_status: RunStatus,
    outcome: RunOutcome,
    manifest_path: Option<&Path>,
) -> Result<(), CoordinatorError> {
    let tx = store
        .connection_mut()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;

    // 验证写锁所有权
    let active_token: Option<String> = tx
        .query_row(
            "SELECT owner_token FROM project_lock WHERE slot = 1",
            [],
            |r| r.get(0),
        )
        .optional()?;
    if active_token.as_deref() != Some(lease.owner_token.as_str()) {
        return Err(CoordinatorError::LockOwnershipMismatch);
    }

    let current_str: String = tx
        .query_row(
            "SELECT status FROM runs WHERE run_id = ?1",
            params![run_id],
            |r| r.get(0),
        )
        .optional()?
        .ok_or_else(|| ProjectStoreError::NotFound(format!("运行 {run_id}")))?;

    let current = RunStatus::parse(&current_str).map_err(ProjectStoreError::CorruptedMetadata)?;
    validate_transition(current, target_status, outcome)?;

    let now = Utc::now().to_rfc3339();
    let started_at_update = matches!(target_status, RunStatus::Preflight | RunStatus::Running);
    let ended_at_update = target_status.is_terminal();
    let manifest_str = manifest_path.map(|p| p.to_string_lossy().to_string());

    tx.execute(
        "UPDATE runs SET
            status = ?2,
            outcome = ?3,
            owner_pid = ?4,
            owner_token = ?5,
            heartbeat_at = ?6,
            manifest_path = COALESCE(?7, manifest_path),
            started_at = CASE WHEN ?8 AND started_at IS NULL THEN ?6 ELSE started_at END,
            ended_at = CASE WHEN ?9 THEN ?6 ELSE ended_at END,
            updated_at = ?6
         WHERE run_id = ?1",
        params![
            run_id,
            target_status.as_str(),
            outcome.as_str(),
            i64::from(lease.owner_pid),
            lease.owner_token,
            now,
            manifest_str,
            started_at_update,
            ended_at_update,
        ],
    )?;

    tx.commit()?;
    Ok(())
}

/// 启动恢复：核对项目锁和所有非终态运行的所有者进程与完成清单。
///
/// - 锁持有进程存活：保留锁，绝不抢占；
/// - 锁持有进程已死：释放陈旧锁；
/// - 非终态运行的所有者已死：
///   - 若其 `manifest_path` 指向完整合法的完成清单，则标记 `completed`；
///   - 否则标记为终态 `interrupted`（`outcome = inconclusive`）。
pub fn recover_stale_runs_and_lock(
    store: &mut ProjectStore,
    liveness: &dyn ProcessLiveness,
) -> Result<RecoveryReport, CoordinatorError> {
    let tx = store
        .connection_mut()
        .transaction_with_behavior(TransactionBehavior::Immediate)?;

    let mut report = RecoveryReport {
        cleared_stale_lock: false,
        recovered_completed_runs: Vec::new(),
        marked_interrupted_runs: Vec::new(),
        active_lock_preserved: None,
    };

    let lock: Option<ProjectLockInfo> = tx
        .query_row(
            "SELECT owner_token, owner_pid, run_id, acquired_at, heartbeat_at FROM project_lock WHERE slot = 1",
            [],
            |r| {
                Ok(ProjectLockInfo {
                    owner_token: r.get(0)?,
                    owner_pid: r.get::<_, i64>(1)? as u32,
                    run_id: r.get(2)?,
                    acquired_at: r.get(3)?,
                    heartbeat_at: r.get(4)?,
                })
            },
        )
        .optional()?;

    if let Some(info) = lock {
        if liveness.is_process_alive(info.owner_pid) {
            report.active_lock_preserved = Some(info);
        } else {
            tx.execute("DELETE FROM project_lock WHERE slot = 1", [])?;
            report.cleared_stale_lock = true;
        }
    }

    // 查出所有非终态运行
    let candidates: Vec<(String, String, Option<u32>, Option<String>)> = {
        let mut stmt = tx.prepare(
            "SELECT run_id, status, owner_pid, manifest_path
             FROM runs
             WHERE status IN ('queued', 'preflight', 'running', 'publishing', 'cancelling')",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<i64>>(2)?.map(|v| v as u32),
                r.get::<_, Option<String>>(3)?,
            ))
        })?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item?);
        }
        out
    };

    let now = Utc::now().to_rfc3339();
    for (run_id, status_str, owner_pid, manifest_path) in candidates {
        let alive = owner_pid.is_some_and(|pid| liveness.is_process_alive(pid));
        if alive {
            continue;
        }

        // 仅当存在已落盘且完全合法的完成清单时才恢复为 completed
        let has_valid_manifest = manifest_path.as_deref().is_some_and(|mp| {
            fs::read_to_string(mp)
                .ok()
                .and_then(|raw| parse_and_validate_manifest(&raw).ok())
                .is_some_and(|m| manifest_is_acceptable_for_compare(&m).is_ok())
        });

        let current = RunStatus::parse(&status_str).unwrap_or(RunStatus::Running);
        if has_valid_manifest && current == RunStatus::Publishing {
            tx.execute(
                "UPDATE runs SET status = 'completed', ended_at = COALESCE(ended_at, ?2), updated_at = ?2 WHERE run_id = ?1",
                params![run_id, now],
            )?;
            report.recovered_completed_runs.push(run_id);
        } else {
            tx.execute(
                "UPDATE runs SET status = 'interrupted', outcome = 'inconclusive', ended_at = COALESCE(ended_at, ?2), updated_at = ?2 WHERE run_id = ?1",
                params![run_id, now],
            )?;
            report.marked_interrupted_runs.push(run_id);
        }
    }

    tx.commit()?;
    Ok(report)
}
