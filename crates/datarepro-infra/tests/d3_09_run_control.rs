//! D3-09 取消标记：活动任务只接受一次写入，消费后不可再用。
use datarepro_core::project::{ProjectMode, RetentionPolicy};
use datarepro_infra::project_store::ProjectStore;
use datarepro_infra::run_control::{
    cancel_marker, cancel_requested, consume_cancel_marker, query_run_status, request_run_cancel,
};
use std::fs;
use std::path::PathBuf;

fn temp_dir(label: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("datarepro_d3_09_{}_{}", label, std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    dir
}

#[test]
fn cancel_marker_is_single_use_and_terminal_cancel_keeps_status() {
    let root = temp_dir("marker");
    let (store, _) = ProjectStore::create(
        &root,
        "取消标记",
        ProjectMode::DualImport,
        RetentionPolicy::WorkSession,
    )
    .unwrap();
    store
        .insert_run_summary(
            "run-active-1",
            None,
            ProjectMode::DualImport,
            "running",
            "not_executed",
        )
        .unwrap();
    store
        .insert_run_summary(
            "run-done-1",
            None,
            ProjectMode::DualImport,
            "completed",
            "unapproved_differences",
        )
        .unwrap();
    drop(store);

    let first = request_run_cancel(&root, "run-active-1").unwrap();
    assert!(first.accepted);
    assert!(!first.unchanged);
    assert_eq!(first.status, "running");
    assert!(cancel_requested(&root, "run-active-1"));
    assert!(cancel_marker(&root, "run-active-1").is_file());

    let second = request_run_cancel(&root, "run-active-1").unwrap();
    assert!(!second.accepted);
    assert!(!second.unchanged);
    assert_eq!(second.status, "running");

    assert!(consume_cancel_marker(&root, "run-active-1").unwrap());
    assert!(!cancel_requested(&root, "run-active-1"));
    assert!(!consume_cancel_marker(&root, "run-active-1").unwrap());

    let terminal = request_run_cancel(&root, "run-done-1").unwrap();
    assert!(terminal.unchanged);
    assert!(!terminal.accepted);
    assert_eq!(terminal.status, "completed");
    assert_eq!(terminal.outcome, "unapproved_differences");
    assert!(!cancel_requested(&root, "run-done-1"));

    let status = query_run_status(&root, "run-done-1").unwrap();
    assert!(status.terminal);
    assert_eq!(status.status, "completed");

    let missing = request_run_cancel(&root, "run-missing").unwrap_err();
    assert!(missing.to_string().contains("本项目没有该任务"));

    let _ = fs::remove_dir_all(&root);
}
