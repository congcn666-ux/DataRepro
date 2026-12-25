//! DataRepro 基础设施适配层。
//!
//! 承载文件解析、SQLite 存储、进程隔离、制品发布与报告渲染等 I/O 实现。

pub mod adapter_process;
pub mod adapter_registry;
pub mod adapter_selfcheck;
pub mod artifact_publish;
pub mod baseline_check;
pub mod candidate_rebuild;
pub mod candidate_verdict;
pub mod case_expect;
pub mod case_pack;
pub mod case_publish;
pub mod case_verify;
pub mod commit_accept;
pub mod compare_service;
pub mod csv_reader;
pub mod diff_store;
pub mod dual_compare;
pub mod hash;
pub mod history_store;
pub mod input_intake;
pub mod inspect_service;
pub mod invocation;
pub mod profiler_runner;
pub mod project_lock;
pub mod project_store;
pub mod reduce_checkpoint;
pub mod reduce_public;
pub mod reduce_recover;
pub mod reduce_verify;
pub mod report_builder;
pub mod report_export;
pub mod run_control;
pub mod sanitize_copy;
pub mod sanitize_export;
pub mod sanitize_verify;
pub mod snapshot_merge;
pub mod snapshot_store;
pub mod source_trace;
pub mod synthetic;
pub mod target_store;
pub mod xlsx_preflight;
pub mod xlsx_reader;

use std::path::{Path, PathBuf};

/// 校验工作目录是否存在且为可访问目录，用于避免在无效路径静默失败。
pub fn verify_working_dir(dir: &Path) -> Result<PathBuf, String> {
    if !dir.exists() {
        return Err(format!("工作目录不存在: {}", dir.display()));
    }
    if !dir.is_dir() {
        return Err(format!("指定路径不是目录: {}", dir.display()));
    }
    dir.canonicalize()
        .map_err(|err| format!("无法规范化工作目录 {}: {err}", dir.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verify_working_dir_rejects_missing_path() {
        let missing = std::env::temp_dir().join("datarepro_nonexistent_dir_d0_01");
        let err = verify_working_dir(&missing).unwrap_err();
        assert!(err.contains("工作目录不存在"));
    }
}
