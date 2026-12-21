//! 输入字节固定、魔数识别、只读副本制作与源状态一致性核验（D1-05）。

use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use chrono::Utc;
use datarepro_core::project::RetentionPolicy;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use uuid::Uuid;

use crate::hash::{sha256_file_prefixed, sha256_prefixed};

/// 文件真实内容识别结果（不仅看扩展名）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DetectedFileKind {
    CsvText,
    XlsxContainer,
    UnknownBinary,
}

/// 源文件在某一时刻的轻量状态快照。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceFileState {
    pub size_bytes: u64,
    pub modified_unix_ns: Option<u128>,
}

/// 成功固定后的只读输入清单。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntakeManifest {
    pub input_id: String,
    pub original_name: String,
    pub digest: String,
    pub size_bytes: u64,
    pub detected_kind: DetectedFileKind,
    pub retention_policy: RetentionPolicy,
    pub available_space_bytes: u64,
    pub pre_copy_state: SourceFileState,
    pub post_copy_state: SourceFileState,
    pub copy_path: PathBuf,
    pub manifest_path: PathBuf,
    pub created_at: String,
}

/// 输入固定阶段错误。
#[derive(Debug, Error)]
pub enum IntakeError {
    #[error("输入文件不存在或不是普通文件: {0}")]
    SourceNotFound(PathBuf),
    #[error("工作区磁盘可用空间不足（需要 {required_bytes} 字节，可用 {available_bytes} 字节）")]
    InsufficientDiskSpace {
        required_bytes: u64,
        available_bytes: u64,
    },
    #[error("复制期间源文件发生变化（{reason}），已拒绝不稳定副本")]
    SourceChangedDuringCopy { reason: String },
    #[error("I/O 错误: {0}")]
    Io(#[from] std::io::Error),
    #[error("序列化清单失败: {0}")]
    Json(#[from] serde_json::Error),
}

/// 磁盘可用空间查询抽象（生产查 OS，测试可注入不足场景）。
pub trait SpaceChecker {
    fn available_bytes(&self, dir: &Path) -> Result<u64, std::io::Error>;
}

/// 操作系统原生可用空间查询器。
#[derive(Debug, Default, Clone, Copy)]
pub struct OsSpaceChecker;

impl SpaceChecker for OsSpaceChecker {
    fn available_bytes(&self, dir: &Path) -> Result<u64, std::io::Error> {
        os_available_space(dir)
    }
}

#[cfg(windows)]
fn os_available_space(dir: &Path) -> Result<u64, std::io::Error> {
    use std::os::windows::ffi::OsStrExt;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetDiskFreeSpaceExW(
            directory_name: *const u16,
            free_bytes_available: *mut u64,
            total_number_of_bytes: *mut u64,
            total_number_of_free_bytes: *mut u64,
        ) -> i32;
    }

    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut free_avail: u64 = 0;
    let mut total: u64 = 0;
    let mut total_free: u64 = 0;
    // SAFETY: Win32 只读卷可用空间查询，参数均有效且以 NUL 结尾。
    let ok =
        unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut free_avail, &mut total, &mut total_free) };
    if ok == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(free_avail)
}

#[cfg(not(windows))]
fn os_available_space(_dir: &Path) -> Result<u64, std::io::Error> {
    Ok(u64::MAX)
}

/// 复制选项（含测试可注入的并发篡改钩子）。
pub struct IntakeOptions<'a> {
    pub retention_policy: RetentionPolicy,
    /// 除 2 倍文件大小外额外预留的安全空间（字节）。
    pub safety_margin_bytes: u64,
    /// 仅用于测试：在完成流式复制之后、源状态复核之前触发的回调。
    pub after_copy_hook: Option<&'a dyn Fn(&Path)>,
}

impl Default for IntakeOptions<'_> {
    fn default() -> Self {
        Self {
            retention_policy: RetentionPolicy::WorkSession,
            safety_margin_bytes: 1024 * 1024,
            after_copy_hook: None,
        }
    }
}

fn capture_state(path: &Path) -> Result<SourceFileState, IntakeError> {
    let meta = fs::metadata(path)?;
    if !meta.is_file() {
        return Err(IntakeError::SourceNotFound(path.to_path_buf()));
    }
    let modified_unix_ns = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos());
    Ok(SourceFileState {
        size_bytes: meta.len(),
        modified_unix_ns,
    })
}

/// 根据文件前导字节魔数识别真实文件类型。
pub fn detect_file_kind_from_prefix(prefix: &[u8]) -> DetectedFileKind {
    // ZIP / OOXML 容器魔数：PK\x03\x04 或空归档 PK\x05\x06
    if prefix.len() >= 4
        && (prefix.starts_with(&[0x50, 0x4B, 0x03, 0x04])
            || prefix.starts_with(&[0x50, 0x4B, 0x05, 0x06]))
    {
        return DetectedFileKind::XlsxContainer;
    }
    // OLE2 旧版 .xls 等明确二进制魔数
    if prefix.len() >= 4 && prefix.starts_with(&[0xD0, 0xCF, 0x11, 0xE0]) {
        return DetectedFileKind::UnknownBinary;
    }
    // 包含 NUL 字节基本判定为二进制
    if prefix.contains(&0) {
        return DetectedFileKind::UnknownBinary;
    }
    // 截断至 UTF-8 安全边界后校验文本合法性
    if prefix.is_empty() || is_plausible_utf8_prefix(prefix) {
        return DetectedFileKind::CsvText;
    }
    DetectedFileKind::UnknownBinary
}

fn is_plausible_utf8_prefix(bytes: &[u8]) -> bool {
    match std::str::from_utf8(bytes) {
        Ok(_) => true,
        Err(err) => {
            // 若错误仅出现在末尾不完整多字节序列（最多 3 字节）则仍为合法 UTF-8 前缀
            err.error_len().is_none() && (bytes.len() - err.valid_up_to()) <= 3
        }
    }
}

/// 固定源文件字节到指定工作区目录，生成只读副本与清单。
pub fn intake_input_file(
    source_path: &Path,
    workspace_inputs_dir: &Path,
    options: &IntakeOptions<'_>,
    space_checker: &dyn SpaceChecker,
) -> Result<IntakeManifest, IntakeError> {
    if !source_path.exists() || !source_path.is_file() {
        return Err(IntakeError::SourceNotFound(source_path.to_path_buf()));
    }

    fs::create_dir_all(workspace_inputs_dir)?;
    let pre_state = capture_state(source_path)?;

    let required_bytes = pre_state
        .size_bytes
        .saturating_mul(2)
        .saturating_add(options.safety_margin_bytes);
    let available_space_bytes = space_checker.available_bytes(workspace_inputs_dir)?;
    if available_space_bytes < required_bytes {
        return Err(IntakeError::InsufficientDiskSpace {
            required_bytes,
            available_bytes: available_space_bytes,
        });
    }

    let input_id = format!("inp_{}", Uuid::new_v4().simple());
    let original_name = source_path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "unnamed".to_string());

    let item_dir = workspace_inputs_dir.join(&input_id);
    fs::create_dir_all(&item_dir)?;

    let tmp_copy = item_dir.join("payload.tmp");
    let final_copy = item_dir.join(&original_name);
    let manifest_tmp = item_dir.join("intake_manifest.json.tmp");
    let manifest_final = item_dir.join("intake_manifest.json");

    // 单遍流式复制 + SHA-256 计算 + 魔数采样
    let (copied_bytes, copy_digest, detected_kind) = {
        let src_file = File::open(source_path)?;
        let mut reader = BufReader::new(src_file);
        let dst_file = File::create(&tmp_copy)?;
        let mut writer = BufWriter::new(dst_file);

        let mut hasher = Sha256::new();
        let mut buf = [0u8; 32 * 1024];
        let mut total_read: u64 = 0;
        let mut prefix_sample = Vec::with_capacity(512);

        loop {
            let n = reader.read(&mut buf)?;
            if n == 0 {
                break;
            }
            if prefix_sample.len() < 512 {
                let take = (512 - prefix_sample.len()).min(n);
                prefix_sample.extend_from_slice(&buf[..take]);
            }
            hasher.update(&buf[..n]);
            writer.write_all(&buf[..n])?;
            total_read += n as u64;
        }
        writer.flush()?;

        let hex_digest = sha256_prefixed_from_finalize(&hasher.finalize());
        let kind = detect_file_kind_from_prefix(&prefix_sample);
        (total_read, hex_digest, kind)
    };

    if let Some(hook) = options.after_copy_hook {
        hook(source_path);
    }

    // 复制后核对源文件状态与摘要：任何变化立即清理并拒绝
    let post_state = match capture_state(source_path) {
        Ok(s) => s,
        Err(err) => {
            let _ = fs::remove_dir_all(&item_dir);
            return Err(IntakeError::SourceChangedDuringCopy {
                reason: format!("复制后无法再次读取源文件: {err}"),
            });
        }
    };

    if copied_bytes != pre_state.size_bytes
        || post_state.size_bytes != pre_state.size_bytes
        || post_state.modified_unix_ns != pre_state.modified_unix_ns
    {
        let _ = fs::remove_dir_all(&item_dir);
        return Err(IntakeError::SourceChangedDuringCopy {
            reason: format!(
                "文件大小或修改时间变化（前={:?}，后={:?}，复制={}字节）",
                pre_state, post_state, copied_bytes
            ),
        });
    }

    let post_digest = match sha256_file_prefixed(source_path) {
        Ok(d) => d,
        Err(reason) => {
            let _ = fs::remove_dir_all(&item_dir);
            return Err(IntakeError::SourceChangedDuringCopy { reason });
        }
    };

    if post_digest != copy_digest {
        let _ = fs::remove_dir_all(&item_dir);
        return Err(IntakeError::SourceChangedDuringCopy {
            reason: format!("复制后源文件摘要({post_digest})与副本摘要({copy_digest})不一致"),
        });
    }

    // 原子落位并设为只读副本
    fs::rename(&tmp_copy, &final_copy)?;
    let mut perms = fs::metadata(&final_copy)?.permissions();
    perms.set_readonly(true);
    fs::set_permissions(&final_copy, perms)?;

    let manifest = IntakeManifest {
        input_id,
        original_name,
        digest: copy_digest,
        size_bytes: copied_bytes,
        detected_kind,
        retention_policy: options.retention_policy,
        available_space_bytes,
        pre_copy_state: pre_state,
        post_copy_state: post_state,
        copy_path: final_copy,
        manifest_path: manifest_final.clone(),
        created_at: Utc::now().to_rfc3339(),
    };

    fs::write(&manifest_tmp, serde_json::to_vec_pretty(&manifest)?)?;
    fs::rename(&manifest_tmp, &manifest_final)?;

    Ok(manifest)
}

fn sha256_prefixed_from_finalize(raw: &[u8]) -> String {
    // 复用 sha256_prefixed 需传原文；此处直接十六进制编码摘要字节
    const LUT: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(7 + raw.len() * 2);
    out.push_str("sha256:");
    for &b in raw {
        out.push(LUT[(b >> 4) as usize] as char);
        out.push(LUT[(b & 0x0f) as usize] as char);
    }
    let _ = sha256_prefixed; // 保持 hash 模块一致引用
    out
}
