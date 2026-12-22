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
    process::{Child, ExitStatus, Stdio},
    thread,
    time::Instant,
};

/// 仅描述进程退出，不代表导入已提交。提交确认由清单验收完成。
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProcessResult {
    pub invocation_id: String,
    pub pid: Option<u32>,
    pub exit_code: Option<i32>,
    pub elapsed_ms: u64,
    pub stdout: StreamLog,
    pub stderr: StreamLog,
    pub failure: Option<AdapterDiagnostics>,
}

fn terminate(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

fn drain_and_wait(child: &mut Child) -> io::Result<(ExitStatus, StreamLog, StreamLog)> {
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("缺少 stdout 管道"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| io::Error::other("缺少 stderr 管道"))?;
    let out = thread::Builder::new().spawn(move || drain(stdout))?;
    let err = match thread::Builder::new().spawn(move || drain(stderr)) {
        Ok(handle) => handle,
        Err(e) => {
            terminate(child);
            let _ = out.join();
            return Err(e);
        }
    };
    let status = child.wait();
    if status.is_err() {
        terminate(child);
    }
    let stdout = out.join();
    let stderr = err.join();
    let joined = |r: thread::Result<io::Result<StreamLog>>| {
        r.map_err(|_| io::Error::other("读取日志线程异常"))?
    };
    Ok((status?, joined(stdout)?, joined(stderr)?))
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
        stdout: StreamLog::default(),
        stderr: StreamLog::default(),
        failure: None,
    };
    let start = Instant::now();
    #[cfg(windows)]
    let spawned = windows::Tree::spawn(&mut command);
    #[cfg(not(windows))]
    let spawned = command.spawn().map(|child| (child, ()));
    match spawned {
        Err(err) => {
            result.failure = Some(failure(
                format!("调用 {id} 启动失败（{:?}）", err.kind()),
                false,
            ))
        }
        Ok((mut child, _tree)) => {
            result.pid = Some(child.id());
            match drain_and_wait(&mut child) {
                Ok((status, out, err)) => {
                    result.exit_code = status.code();
                    result.stdout = out;
                    result.stderr = err;
                    if !status.success() {
                        result.failure = Some(failure(
                            format!("调用 {id} 导入器异常退出（{status}）"),
                            false,
                        ));
                    }
                }
                Err(err) => {
                    terminate(&mut child);
                    result.failure = Some(failure(
                        format!("调用 {id} 等待进程或读取管道失败（{:?}）", err.kind()),
                        true,
                    ));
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
