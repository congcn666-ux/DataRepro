//! 预览与全量剖析执行器 + 输入/选项绑定缓存（D1-09）。

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use datarepro_core::profiler::{StreamingProfiler, TableProfileReport, PREVIEW_ROW_LIMIT};
use datarepro_core::tabular::CsvReadOptions;
use thiserror::Error;

use crate::csv_reader::{CsvReadError, CsvStreamReader};
use crate::hash::{sha256_file_prefixed, sha256_prefixed};
use crate::xlsx_reader::{read_xlsx_rows, XlsxReadError};

/// 剖析运行模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ProfileMode {
    PreviewOnly,
    FullScan,
}

/// 缓存键：严格绑定文件内容摘要、解析设置摘要与扫描范围。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ProfileCacheKey {
    pub input_digest: String,
    pub parse_options_digest: String,
    pub mode: ProfileMode,
}

/// 内存剖析缓存（仅保存已完成且非取消的结果）。
#[derive(Debug, Default)]
pub struct ProfileCache {
    entries: BTreeMap<ProfileCacheKey, TableProfileReport>,
}

impl ProfileCache {
    pub fn get(&self, key: &ProfileCacheKey) -> Option<&TableProfileReport> {
        self.entries.get(key)
    }

    pub fn insert(&mut self, key: ProfileCacheKey, report: TableProfileReport) {
        // 取消后的不完整报告禁止进入全量缓存
        if matches!(
            report.scope,
            datarepro_core::profiler::ProfileScope::PartialCancelled { .. }
        ) {
            return;
        }
        self.entries.insert(key, report);
    }
}

/// 剖析执行错误。
#[derive(Debug, Error)]
pub enum ProfileRunError {
    #[error("计算输入摘要失败: {0}")]
    Hash(String),
    #[error("CSV 读取失败: {0}")]
    Csv(#[from] CsvReadError),
    #[error("XLSX 读取失败: {0}")]
    Xlsx(#[from] XlsxReadError),
    #[error("序列化解析选项失败: {0}")]
    Json(#[from] serde_json::Error),
}

/// 对 CSV 文件执行预览（上限 200 行）或全量剖析，带可选缓存与取消标志。
pub fn profile_csv_file(
    path: &Path,
    options: &CsvReadOptions,
    mode: ProfileMode,
    cancel_flag: Option<&AtomicBool>,
    cache: Option<&mut ProfileCache>,
) -> Result<(TableProfileReport, bool), ProfileRunError> {
    let input_digest = sha256_file_prefixed(path).map_err(ProfileRunError::Hash)?;
    let parse_options_digest = sha256_prefixed(&serde_json::to_vec(options)?);
    let key = ProfileCacheKey {
        input_digest: input_digest.clone(),
        parse_options_digest: parse_options_digest.clone(),
        mode,
    };

    if let Some(ref c) = cache {
        if let Some(hit) = c.get(&key) {
            return Ok((hit.clone(), true));
        }
    }

    let mut reader = CsvStreamReader::open_path(path, options.clone())?;
    let limit = match mode {
        ProfileMode::PreviewOnly => Some(PREVIEW_ROW_LIMIT),
        ProfileMode::FullScan => None,
    };
    let mut profiler = StreamingProfiler::new(
        &reader.header().columns,
        input_digest,
        parse_options_digest,
        limit,
    );

    let mut cancelled = false;
    while !profiler.reached_limit() {
        if cancel_flag.is_some_and(|f| f.load(Ordering::Relaxed)) {
            cancelled = true;
            break;
        }
        match reader.next_row()? {
            Some(row) => profiler.push_row(&row),
            None => break,
        }
    }

    let report = profiler.finish(cancelled);
    if !cancelled {
        if let Some(c) = cache {
            c.insert(key, report.clone());
        }
    }
    Ok((report, false))
}

/// 对 XLSX 文件执行预览（上限 200 行）或全量剖析，带可选缓存与取消标志。
pub fn profile_xlsx_file(
    path: &Path,
    mode: ProfileMode,
    cancel_flag: Option<&AtomicBool>,
    cache: Option<&mut ProfileCache>,
) -> Result<(TableProfileReport, bool), ProfileRunError> {
    let input_digest = sha256_file_prefixed(path).map_err(ProfileRunError::Hash)?;
    let parse_options_digest = sha256_prefixed(b"xlsx:pure_value_v1");
    let key = ProfileCacheKey {
        input_digest: input_digest.clone(),
        parse_options_digest: parse_options_digest.clone(),
        mode,
    };

    if let Some(ref c) = cache {
        if let Some(hit) = c.get(&key) {
            return Ok((hit.clone(), true));
        }
    }

    let limit = match mode {
        ProfileMode::PreviewOnly => Some(PREVIEW_ROW_LIMIT),
        ProfileMode::FullScan => None,
    };

    let read_out = read_xlsx_rows(path, cancel_flag)?;
    let mut profiler = StreamingProfiler::new(
        &read_out.header.columns,
        input_digest,
        parse_options_digest,
        limit,
    );

    let mut cancelled = false;
    for row in &read_out.rows {
        if profiler.reached_limit() {
            break;
        }
        if cancel_flag.is_some_and(|f| f.load(Ordering::Relaxed)) {
            cancelled = true;
            break;
        }
        profiler.push_row(row);
    }

    let report = profiler.finish(cancelled);
    if !cancelled {
        if let Some(c) = cache {
            c.insert(key, report.clone());
        }
    }
    Ok((report, false))
}
