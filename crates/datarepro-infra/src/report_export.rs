//! 离线 HTML 与 JSON 报告导出（暂存后发布、绝不覆盖已有文件、磁盘空间预检，D2-09 / F15-T02）。

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use chrono::Utc;
use datarepro_core::report::{
    render_report_html, ReportBuildOptions, ReportSummaryModel, ReportTruncationInfo,
};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

use crate::artifact_publish::ensure_artifacts_table;
use crate::hash::sha256_file_prefixed;
use crate::input_intake::SpaceChecker;
use crate::project_store::ProjectStore;
use crate::report_builder::{build_report_summary_for_run, ReportBuildError};

/// 导出报告格式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportExportFormat {
    Html,
    Json,
    Both,
}

/// 单个导出文件元数据。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportedReportFile {
    pub format: String,
    pub path: PathBuf,
    pub size_bytes: u64,
    pub digest: String,
}

/// 报告导出结果摘要。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportedReportResult {
    pub report_id: String,
    pub run_id: String,
    pub masking_applied: bool,
    pub includes_raw_values: bool,
    pub truncation: ReportTruncationInfo,
    pub files: Vec<ExportedReportFile>,
    pub generated_at: String,
}

/// 报告导出错误。
#[derive(Debug, Error)]
pub enum ReportExportError {
    #[error("目标报告文件已存在，拒绝覆盖以保护历史原件: {}", .0.display())]
    TargetAlreadyExists(PathBuf),
    #[error("输出目录可用磁盘空间不足（需要 {required_bytes} 字节，可用 {available_bytes} 字节），已中止导出且未改动原件")]
    InsufficientDiskSpace {
        required_bytes: u64,
        available_bytes: u64,
    },
    #[error("文件名模板 `{0}` 非法，不可包含路径分隔符或为空")]
    InvalidFileStem(String),
    #[error("构建报告摘要失败: {0}")]
    Build(#[from] ReportBuildError),
    #[error("I/O 错误: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON 序列化失败: {0}")]
    Json(#[from] serde_json::Error),
}

/// 将指定运行的统一摘要模型导出为离线 HTML / JSON（先暂存校验，再发布到新路径，绝不覆盖已有文件）。
#[allow(clippy::too_many_arguments)]
pub fn export_run_report(
    project: &ProjectStore,
    run_id: &str,
    out_dir: &Path,
    file_stem: Option<&str>,
    format: ReportExportFormat,
    options: &ReportBuildOptions,
    space_checker: &dyn SpaceChecker,
) -> Result<ExportedReportResult, ReportExportError> {
    let stem = match file_stem {
        Some(s) => {
            if s.is_empty()
                || s.contains('/')
                || s.contains('\\')
                || s.contains("..")
                || s.contains(':')
            {
                return Err(ReportExportError::InvalidFileStem(s.to_string()));
            }
            s.to_string()
        }
        None => format!("report_{run_id}"),
    };

    // 1. 先检查目标文件是否存在：任一已存在直接拒绝，绝不改动或覆盖已有文件
    let want_html = matches!(format, ReportExportFormat::Html | ReportExportFormat::Both);
    let want_json = matches!(format, ReportExportFormat::Json | ReportExportFormat::Both);

    let html_target = out_dir.join(format!("{stem}.html"));
    let json_target = out_dir.join(format!("{stem}.json"));

    if want_html && html_target.exists() {
        return Err(ReportExportError::TargetAlreadyExists(html_target));
    }
    if want_json && json_target.exists() {
        return Err(ReportExportError::TargetAlreadyExists(json_target));
    }

    // 2. 构建唯一事实源摘要模型并提前在内存渲染出待写字节
    let model: ReportSummaryModel = build_report_summary_for_run(project, run_id, options)?;
    let mut planned: Vec<(&'static str, PathBuf, Vec<u8>)> = Vec::new();
    if want_json {
        let json_bytes = serde_json::to_vec_pretty(&model)?;
        planned.push(("json", json_target, json_bytes));
    }
    if want_html {
        let html_bytes = render_report_html(&model).into_bytes();
        planned.push(("html", html_target, html_bytes));
    }

    // 3. 确保输出目录存在并校验目标卷磁盘可用空间（至少 2 倍总字节 + 64 KiB 安全余量）
    fs::create_dir_all(out_dir)?;
    let total_payload: u64 = planned.iter().map(|(_, _, b)| b.len() as u64).sum();
    let required_bytes = total_payload.saturating_mul(2).saturating_add(64 * 1024);
    let available_bytes = space_checker.available_bytes(out_dir)?;
    if available_bytes < required_bytes {
        return Err(ReportExportError::InsufficientDiskSpace {
            required_bytes,
            available_bytes,
        });
    }

    // 4. 先写同卷暂存文件并刷盘，全部成功后逐一发布；任一步失败清理全部暂存文件
    let staging_nonce = Uuid::new_v4().simple().to_string();
    let mut staged: Vec<(&'static str, PathBuf, PathBuf, u64)> = Vec::new();
    for (fmt, target, bytes) in &planned {
        let tmp_name = format!(
            ".{}.{}.tmp",
            target
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "report".to_string()),
            staging_nonce
        );
        let tmp_path = out_dir.join(tmp_name);
        let write_res = (|| -> Result<(), std::io::Error> {
            let mut f = File::create(&tmp_path)?;
            f.write_all(bytes)?;
            f.sync_all()?;
            Ok(())
        })();
        if let Err(err) = write_res {
            cleanup_temp_files(&staged, Some(&tmp_path));
            return Err(ReportExportError::Io(err));
        }
        staged.push((fmt, tmp_path, target.clone(), bytes.len() as u64));
    }

    // 5. 发布前二次确认目标仍不存在（防并发覆盖），然后原子改名发布
    for (_, _, target, _) in &staged {
        if target.exists() {
            cleanup_temp_files(&staged, None);
            return Err(ReportExportError::TargetAlreadyExists(target.clone()));
        }
    }

    let mut published: Vec<ExportedReportFile> = Vec::with_capacity(staged.len());
    for (fmt, tmp_path, target, size_bytes) in &staged {
        if let Err(err) = fs::rename(tmp_path, target) {
            cleanup_temp_files(&staged, None);
            return Err(ReportExportError::Io(err));
        }
        let digest = sha256_file_prefixed(target).map_err(std::io::Error::other)?;
        published.push(ExportedReportFile {
            format: (*fmt).to_string(),
            path: target.clone(),
            size_bytes: *size_bytes,
            digest,
        });
    }

    // 6. 在项目 artifacts 表留存导出制品登记（尽力登记，若外部只读也不破坏导出）
    if ensure_artifacts_table(project).is_ok() {
        let now = Utc::now().to_rfc3339();
        for f in &published {
            let art_id = format!("art_{}_{}_{}", run_id, model.report_id, f.format);
            // 外部导出只登记文件名和摘要，不能按项目相对路径检查。
            let relative = project.root().canonicalize().ok().and_then(|root| {
                let target = f.path.canonicalize().ok()?;
                Some(target.strip_prefix(root).ok()?.to_str()?.replace('\\', "/"))
            });
            let (kind, rel_or_name) = match relative {
                Some(path) => (format!("report_{}", f.format), path),
                None => (
                    format!("external_report_{}", f.format),
                    f.path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned(),
                ),
            };
            let _ = project.connection().execute(
                "INSERT OR IGNORE INTO artifacts (
                    artifact_id, run_id, artifact_type, relative_path, size_bytes, digest, created_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    art_id,
                    run_id,
                    kind,
                    rel_or_name,
                    f.size_bytes as i64,
                    f.digest,
                    now,
                ],
            );
        }
    }

    Ok(ExportedReportResult {
        report_id: model.report_id,
        run_id: model.run.run_id,
        masking_applied: model.masking_applied,
        includes_raw_values: model.includes_raw_values,
        truncation: model.truncation,
        files: published,
        generated_at: model.generated_at,
    })
}

fn cleanup_temp_files(staged: &[(&'static str, PathBuf, PathBuf, u64)], extra: Option<&Path>) {
    for (_, tmp, _, _) in staged {
        let _ = fs::remove_file(tmp);
    }
    if let Some(p) = extra {
        let _ = fs::remove_file(p);
    }
}
