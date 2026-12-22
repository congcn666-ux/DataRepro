//! 受信适配器的进程调用与有界诊断。外部原文永不进入可序列化结果。
#[cfg(windows)]
mod windows;
use serde::{Deserialize, Serialize};
use std::io::{self, Read};

const PREFIX_LIMIT: usize = 16 * 1024;
const LINE_LIMIT: usize = 64;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LineKind {
    Error,
    Warning,
    Info,
    Redacted,
}

#[derive(Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct StreamLog {
    pub bytes: u64,
    pub lines: u64,
    pub truncated: bool,
    /// 按原始行序排列，索引从零开始。
    pub preview: Vec<LineKind>,
}

fn classify(line: &[u8]) -> LineKind {
    let first = line
        .split(|b| b.is_ascii_whitespace() || *b == b':')
        .next()
        .unwrap_or_default();
    if first.eq_ignore_ascii_case(b"error") {
        LineKind::Error
    } else if first.eq_ignore_ascii_case(b"warn") || first.eq_ignore_ascii_case(b"warning") {
        LineKind::Warning
    } else if first.eq_ignore_ascii_case(b"info") {
        LineKind::Info
    } else {
        LineKind::Redacted
    }
}

fn drain(mut reader: impl Read) -> io::Result<StreamLog> {
    let mut log = StreamLog::default();
    let mut prefix = Vec::with_capacity(PREFIX_LIMIT);
    let mut buf = [0u8; 8192];
    let mut partial = false;
    loop {
        let n = match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        };
        log.bytes += n as u64;
        log.lines += buf[..n].iter().filter(|b| **b == b'\n').count() as u64;
        partial = buf[n - 1] != b'\n';
        let keep = n.min(PREFIX_LIMIT - prefix.len());
        prefix.extend_from_slice(&buf[..keep]);
    }
    log.lines += u64::from(partial);
    log.truncated = log.bytes > PREFIX_LIMIT as u64 || log.lines > LINE_LIMIT as u64;
    log.preview = prefix
        .split_inclusive(|b| *b == b'\n')
        .take(LINE_LIMIT)
        .map(classify)
        .collect();
    Ok(log)
}

use crate::adapter_registry::AdapterRef;
use crate::invocation::{InvocationError, InvocationWorkspace};
use datarepro_core::contract::{AdapterDiagnostics, ErrorCategory};
use std::{
    collections::BTreeMap,
    fs::File,
    io::Write,
    path::Path,
    process::{Child, Stdio},
    thread,
    time::{Duration, Instant},
};

/// 仅描述进程退出，不代表导入已提交。提交确认由清单验收完成。
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProcessResult {
    pub invocation_id: String,
    pub pid: Option<u32>,
    pub exit_code: Option<i32>,
    pub elapsed_ms: u64,
    pub forced: bool,
    pub quarantined: bool,
    pub stdout: StreamLog,
    pub stderr: StreamLog,
    pub failure: Option<AdapterDiagnostics>,
}

#[derive(Debug, Clone, Copy)]
pub struct ProcessLimits {
    pub timeout: Duration,
    pub grace: Duration,
}

impl Default for ProcessLimits {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(30),
            grace: Duration::from_millis(500),
        }
    }
}

impl InvocationWorkspace {
    /// 取消只绑定这个唯一调用目录。重复请求不重置宽限时间。
    pub fn request_cancel(&self) -> io::Result<bool> {
        if self.root().join("process.json").try_exists()? {
            return Ok(false);
        }
        match File::create_new(self.root().join("cancel.request")) {
            Ok(_) => Ok(true),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(false),
            Err(e) => Err(e),
        }
    }
}

#[cfg(windows)]
use windows::Tree;
#[cfg(not(windows))]
struct Tree;
#[cfg(not(windows))]
impl Tree {
    fn spawn(command: &mut std::process::Command) -> io::Result<(Child, Self)> {
        command.spawn().map(|c| (c, Self))
    }
    fn active(&self) -> io::Result<bool> {
        Ok(false)
    }
    fn stop(&self, child: &mut Child) -> io::Result<()> {
        child.kill()
    }
}

fn stopped(id: &str, category: ErrorCategory) -> AdapterDiagnostics {
    let reason = if category == ErrorCategory::Cancelled {
        "已取消"
    } else {
        "超时"
    };
    AdapterDiagnostics {
        category,
        message: format!("调用 {id} {reason}"),
        retryable: false,
        truncated_detail: None,
    }
}

fn extra_cancelled(extra_cancel: Option<&Path>) -> io::Result<bool> {
    match extra_cancel {
        Some(path) => path.try_exists(),
        None => Ok(false),
    }
}

fn supervise(
    child: &mut Child,
    tree: &Tree,
    workspace: &InvocationWorkspace,
    start: Instant,
    limits: ProcessLimits,
    extra_cancel: Option<&Path>,
    result: &mut ProcessResult,
) -> io::Result<()> {
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("缺少 stdout 管道"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| io::Error::other("缺少 stderr 管道"))?;
    let out = thread::Builder::new().spawn(move || drain(stdout))?;
    let err = thread::Builder::new().spawn(move || drain(stderr))?;
    let mut requested = None;
    let mut forced_at = None;
    let cancel = workspace.root().join("cancel.request");
    loop {
        let status = child.try_wait()?;
        let complete =
            status.is_some() && !tree.active()? && out.is_finished() && err.is_finished();
        if requested.is_none() {
            let category = if cancel.try_exists()? || extra_cancelled(extra_cancel)? {
                Some(ErrorCategory::Cancelled)
            } else if start.elapsed() >= limits.timeout {
                Some(ErrorCategory::Timeout)
            } else {
                None
            };
            if let Some(reason) = category {
                result.failure = Some(stopped(&result.invocation_id, reason));
                requested = Some(Instant::now());
                // 受信适配器可轮询自己的工作目录。写入失败也要继续回收。
                let _ = File::create_new(workspace.root().join("work/cancel.request"));
            }
        }
        if complete {
            let status = status.expect("完成时已有退出状态");
            result.exit_code = status.code();
            result.stdout = out
                .join()
                .map_err(|_| io::Error::other("读取 stdout 线程异常"))??;
            result.stderr = err
                .join()
                .map_err(|_| io::Error::other("读取 stderr 线程异常"))??;
            if result.failure.is_none() && !status.success() {
                result.failure = Some(failure(
                    format!("调用 {} 导入器异常退出（{status}）", result.invocation_id),
                    false,
                ));
            }
            return Ok(());
        }
        if let Some(since) = forced_at {
            if Instant::now().duration_since(since) >= Duration::from_secs(2) {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "无法确认进程树已清空",
                ));
            }
        } else if requested.is_some_and(|t| t.elapsed() >= limits.grace) {
            result.forced = true;
            tree.stop(child)?;
            forced_at = Some(Instant::now());
        }
        thread::sleep(Duration::from_millis(10));
    }
}

fn failure(message: String, retryable: bool) -> AdapterDiagnostics {
    AdapterDiagnostics {
        category: ErrorCategory::ExecutionFailed,
        message,
        retryable,
        truncated_detail: None,
    }
}

/// 用单独参数传递请求清单，不使用 shell。非零退出及启动失败均保留本地诊断。
pub fn run_adapter(
    workspace: &InvocationWorkspace,
    reference: &AdapterRef,
    random_seed: u64,
    test_env: &BTreeMap<String, String>,
) -> Result<ProcessResult, InvocationError> {
    run_with_limits(
        workspace,
        reference,
        random_seed,
        test_env,
        ProcessLimits::default(),
    )
}

pub fn run_with_limits(
    workspace: &InvocationWorkspace,
    reference: &AdapterRef,
    random_seed: u64,
    test_env: &BTreeMap<String, String>,
    limits: ProcessLimits,
) -> Result<ProcessResult, InvocationError> {
    run_with_cancel(workspace, reference, random_seed, test_env, limits, None)
}

/// 与 `run_with_limits` 相同，同时监视运行级取消标记。
pub fn run_with_cancel(
    workspace: &InvocationWorkspace,
    reference: &AdapterRef,
    random_seed: u64,
    test_env: &BTreeMap<String, String>,
    mut limits: ProcessLimits,
    extra_cancel: Option<&Path>,
) -> Result<ProcessResult, InvocationError> {
    if workspace.root().join("QUARANTINED").try_exists()? {
        return Err(InvocationError::Invalid("工作区已隔离，禁止复用"));
    }
    let mut command = workspace.prepare_command(reference, random_seed, test_env)?;
    command
        .arg("--request")
        .arg(workspace.request_path())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let id = &workspace.request().invocation_id;
    let mut result = ProcessResult {
        invocation_id: id.clone(),
        pid: None,
        exit_code: None,
        elapsed_ms: 0,
        forced: false,
        quarantined: false,
        stdout: StreamLog::default(),
        stderr: StreamLog::default(),
        failure: None,
    };
    let start = Instant::now();
    let deadline = chrono::DateTime::parse_from_rfc3339(&workspace.request().deadline_utc)
        .map_err(|_| InvocationError::Invalid("无效截止时间"))?;
    limits.timeout = limits.timeout.min(
        (deadline.to_utc() - chrono::Utc::now())
            .to_std()
            .unwrap_or_default(),
    );
    if workspace.root().join("cancel.request").try_exists()?
        || extra_cancel.is_some_and(|path| path.is_file())
    {
        result.failure = Some(stopped(id, ErrorCategory::Cancelled));
    } else if limits.timeout.is_zero() {
        result.failure = Some(stopped(id, ErrorCategory::Timeout));
    } else {
        match Tree::spawn(&mut command) {
            Err(err) => {
                result.failure = Some(failure(
                    format!("调用 {id} 启动失败（{:?}）", err.kind()),
                    false,
                ))
            }
            Ok((mut child, tree)) => {
                result.pid = Some(child.id());
                if let Err(err) = supervise(
                    &mut child,
                    &tree,
                    workspace,
                    start,
                    limits,
                    extra_cancel,
                    &mut result,
                ) {
                    let _ = tree.stop(&mut child);
                    result.quarantined = true;
                    let _ = File::create_new(workspace.root().join("QUARANTINED"));
                    let mut diagnostic = result
                        .failure
                        .take()
                        .unwrap_or_else(|| failure(format!("调用 {id} 进程监管失败"), false));
                    diagnostic
                        .message
                        .push_str(&format!("，工作区已隔离（{:?}）", err.kind()));
                    result.failure = Some(diagnostic);
                }
            }
        }
    }
    result.elapsed_ms = start.elapsed().as_millis() as u64;
    let mut file = File::create_new(workspace.root().join("process.json"))?;
    file.write_all(&serde_json::to_vec_pretty(&result)?)?;
    file.sync_all()?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_stream_does_not_echo_external_values() {
        let log =
            drain(&b"INFO ok\r\nwarning: SECRET\nERROR token=SECRET\n\xffSECRET"[..]).unwrap();
        assert_eq!(log.lines, 4);
        assert!(!log.truncated);
        assert_eq!(
            log.preview,
            [
                LineKind::Info,
                LineKind::Warning,
                LineKind::Error,
                LineKind::Redacted
            ]
        );
        assert!(!serde_json::to_string(&log).unwrap().contains("SECRET"));
        assert_eq!(drain(io::empty()).unwrap(), StreamLog::default());
        for n in [PREFIX_LIMIT, PREFIX_LIMIT + 1] {
            let log = drain(io::repeat(b'x').take(n as u64)).unwrap();
            assert_eq!(log.truncated, n > PREFIX_LIMIT);
            assert_eq!(log.lines, 1);
        }
        let log = drain(io::repeat(b'\n').take(100_000)).unwrap();
        assert_eq!(log.bytes, 100_000);
        assert_eq!(log.lines, 100_000);
        assert_eq!(log.preview.len(), LINE_LIMIT);
        assert!(log.truncated);
    }
}
