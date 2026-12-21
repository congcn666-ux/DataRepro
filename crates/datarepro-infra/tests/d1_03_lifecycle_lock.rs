use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use datarepro_core::lifecycle::{LifecycleError, RunOutcome, RunStatus};
use datarepro_core::project::{ProjectMode, RetentionPolicy};
use datarepro_infra::project_lock::{
    acquire_project_write_lock, current_project_lock, recover_stale_runs_and_lock,
    refresh_lock_heartbeat, release_project_write_lock, transition_run_state, CoordinatorError,
    ProcessLiveness,
};
use datarepro_infra::project_store::ProjectStore;

struct MockLiveness {
    alive_pids: BTreeSet<u32>,
}

impl MockLiveness {
    fn with_pids(pids: &[u32]) -> Self {
        Self {
            alive_pids: pids.iter().copied().collect(),
        }
    }
}

impl ProcessLiveness for MockLiveness {
    fn is_process_alive(&self, pid: u32) -> bool {
        self.alive_pids.contains(&pid)
    }
}

fn temp_dir(label: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("datarepro_d1_03_{}_{}", label, std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    dir
}

/// 验收用例 F01-T03：双入口同时写入只有一个成功；第二个入口锁冲突但可只读打开；原任务正常继续并完成。
#[test]
fn f01_t03_dual_entry_write_lock_blocks_second_writer_while_allowing_readonly() {
    let root = temp_dir("f01_t03");
    let (mut store_a, _) = ProjectStore::create(
        &root,
        "单写锁测试",
        ProjectMode::DualImport,
        RetentionPolicy::WorkSession,
    )
    .unwrap();
    let run = store_a
        .insert_run_summary(
            "run-active-1",
            None,
            ProjectMode::DualImport,
            "queued",
            "not_executed",
        )
        .unwrap();

    // 第二个独立连接（模拟 CLI 或第二个桌面窗口）
    let (mut store_b, _) = ProjectStore::open(&root).unwrap();
    let liveness = MockLiveness::with_pids(&[1001, 2002]);

    // 入口 A 获取写锁成功
    let lease_a = acquire_project_write_lock(&mut store_a, 1001, Some(&run.run_id), &liveness)
        .expect("entry A acquires lock");

    // 入口 B 尝试写入被拒，返回明确锁信息
    let err_b = acquire_project_write_lock(&mut store_b, 2002, Some("run-other"), &liveness)
        .expect_err("entry B must be blocked by active lock");
    assert!(matches!(
        err_b,
        CoordinatorError::ProjectLocked {
            owner_pid: 1001,
            ..
        }
    ));

    // 锁冲突时入口 B 仍可只读查询项目历史与锁状态
    let lock_info = current_project_lock(&store_b)
        .unwrap()
        .expect("lock visible");
    assert_eq!(lock_info.owner_pid, 1001);
    assert_eq!(store_b.list_runs(true).unwrap().len(), 1);

    // 入口 A 原任务继续执行完整生命周期直到终态 Completed
    refresh_lock_heartbeat(&mut store_a, &lease_a).unwrap();
    transition_run_state(
        &mut store_a,
        &lease_a,
        &run.run_id,
        RunStatus::Preflight,
        RunOutcome::NotExecuted,
        None,
    )
    .unwrap();
    transition_run_state(
        &mut store_a,
        &lease_a,
        &run.run_id,
        RunStatus::Running,
        RunOutcome::NotExecuted,
        None,
    )
    .unwrap();
    transition_run_state(
        &mut store_a,
        &lease_a,
        &run.run_id,
        RunStatus::Publishing,
        RunOutcome::UnapprovedDifferences,
        None,
    )
    .unwrap();
    transition_run_state(
        &mut store_a,
        &lease_a,
        &run.run_id,
        RunStatus::Completed,
        RunOutcome::UnapprovedDifferences,
        None,
    )
    .unwrap();

    // 终态不可回写
    let rewrite_err = transition_run_state(
        &mut store_a,
        &lease_a,
        &run.run_id,
        RunStatus::Running,
        RunOutcome::NotExecuted,
        None,
    )
    .expect_err("terminal run must never be rewritten");
    assert!(matches!(
        rewrite_err,
        CoordinatorError::Lifecycle(LifecycleError::TerminalImmutable { .. })
    ));

    // 释放锁后入口 B 可正常获取新锁
    release_project_write_lock(&mut store_a, &lease_a).unwrap();
    let lease_b = acquire_project_write_lock(&mut store_b, 2002, None, &liveness)
        .expect("entry B succeeds after release");
    release_project_write_lock(&mut store_b, &lease_b).unwrap();

    drop(store_a);
    drop(store_b);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn active_old_lock_cannot_be_stolen_by_age_but_dead_process_is_recovered_as_interrupted() {
    let root = temp_dir("crash_recovery");
    let (mut store, _) = ProjectStore::create(
        &root,
        "异常恢复测试",
        ProjectMode::DualImport,
        RetentionPolicy::WorkSession,
    )
    .unwrap();

    let run = store
        .insert_run_summary(
            "run-crashed-1",
            None,
            ProjectMode::DualImport,
            "queued",
            "not_executed",
        )
        .unwrap();

    let alive_liveness = MockLiveness::with_pids(&[3003, 4004]);
    let lease = acquire_project_write_lock(&mut store, 3003, Some(&run.run_id), &alive_liveness)
        .expect("acquire lock");
    transition_run_state(
        &mut store,
        &lease,
        &run.run_id,
        RunStatus::Preflight,
        RunOutcome::NotExecuted,
        None,
    )
    .unwrap();
    transition_run_state(
        &mut store,
        &lease,
        &run.run_id,
        RunStatus::Running,
        RunOutcome::NotExecuted,
        None,
    )
    .unwrap();

    // 即使把锁心跳伪造成 2 年前的极旧时间戳，只要 PID 3003 仍存活，禁止按年龄夺取！
    store
        .connection()
        .execute(
            "UPDATE project_lock SET acquired_at = '2024-01-01T00:00:00Z', heartbeat_at = '2024-01-01T00:00:00Z' WHERE slot = 1",
            [],
        )
        .unwrap();

    let steal_err = acquire_project_write_lock(&mut store, 4004, None, &alive_liveness)
        .expect_err("must not steal active lock by age");
    assert!(matches!(
        steal_err,
        CoordinatorError::ProjectLocked {
            owner_pid: 3003,
            ..
        }
    ));

    let report_while_alive = recover_stale_runs_and_lock(&mut store, &alive_liveness).unwrap();
    assert!(!report_while_alive.cleared_stale_lock);
    assert!(report_while_alive.marked_interrupted_runs.is_empty());
    assert!(report_while_alive.active_lock_preserved.is_some());

    // 现在模拟 PID 3003 异常崩溃退出（不再存活）
    let dead_liveness = MockLiveness::with_pids(&[4004]);
    let report = recover_stale_runs_and_lock(&mut store, &dead_liveness).unwrap();
    assert!(report.cleared_stale_lock);
    assert_eq!(report.marked_interrupted_runs, vec!["run-crashed-1"]);
    assert!(report.active_lock_preserved.is_none());

    let recovered = store.get_frozen_run("run-crashed-1").unwrap();
    assert_eq!(recovered.status, "interrupted");
    assert_eq!(recovered.outcome, "inconclusive");

    drop(store);
    let _ = fs::remove_dir_all(&root);
}
