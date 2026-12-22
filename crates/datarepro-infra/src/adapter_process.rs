//! 受信适配器的进程调用与有界诊断。外部原文永不进入可序列化结果。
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
