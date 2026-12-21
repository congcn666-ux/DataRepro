use std::fs;
use std::path::{Path, PathBuf};

use datarepro_core::project::RetentionPolicy;
use datarepro_infra::hash::sha256_file_prefixed;
use datarepro_infra::input_intake::{
    detect_file_kind_from_prefix, intake_input_file, DetectedFileKind, IntakeError, IntakeOptions,
    OsSpaceChecker, SpaceChecker,
};

struct FixedSpaceChecker(u64);

impl SpaceChecker for FixedSpaceChecker {
    fn available_bytes(&self, _dir: &Path) -> Result<u64, std::io::Error> {
        Ok(self.0)
    }
}

fn temp_dir(label: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("datarepro_d1_05_{}_{}", label, std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    dir
}

/// 清理含只读副本的临时目录辅助函数（Windows 删除只读文件前需解除 readonly）。
#[allow(clippy::permissions_set_readonly_false)]
fn cleanup_dir(dir: &Path) {
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                cleanup_dir(&p);
            } else if let Ok(meta) = fs::metadata(&p) {
                let mut perms = meta.permissions();
                if perms.readonly() {
                    perms.set_readonly(false);
                    let _ = fs::set_permissions(&p, perms);
                }
            }
        }
    }
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn chinese_path_input_creates_readonly_copy_and_keeps_source_digest_unchanged() {
    let root = temp_dir("中文 路径 测试");
    let src_dir = root.join("源目录 含空格");
    let work_inputs = root.join("工作区 inputs");
    fs::create_dir_all(&src_dir).unwrap();

    let source = src_dir.join("商品清单_2026.csv");
    let payload = "\u{feff}sku,name,amount\n00123,中文商品,125.00\n";
    fs::write(&source, payload).unwrap();
    let digest_before = sha256_file_prefixed(&source).unwrap();

    let manifest = intake_input_file(
        &source,
        &work_inputs,
        &IntakeOptions::default(),
        &OsSpaceChecker,
    )
    .expect("intake chinese path csv");

    assert_eq!(manifest.detected_kind, DetectedFileKind::CsvText);
    assert_eq!(manifest.digest, digest_before);
    assert_eq!(manifest.digest, sha256_file_prefixed(&source).unwrap());
    assert!(manifest.copy_path.exists());
    assert!(manifest.manifest_path.exists());
    assert!(fs::metadata(&manifest.copy_path)
        .unwrap()
        .permissions()
        .readonly());
    assert_eq!(fs::read_to_string(&manifest.copy_path).unwrap(), payload);

    cleanup_dir(&root);
}

#[test]
fn source_replaced_during_copy_is_rejected_with_no_manifest_left_behind() {
    let root = temp_dir("source_changed");
    let work_inputs = root.join("inputs");
    fs::create_dir_all(&root).unwrap();

    let source = root.join("live.csv");
    fs::write(&source, "sku,qty\n123,10\n").unwrap();

    let tamper_hook = |path: &Path| {
        // 模拟复制过程中源文件被外部程序替换为同长度但不同内容
        fs::write(path, "sku,qty\n123,99\n").unwrap();
    };

    let options = IntakeOptions {
        retention_policy: RetentionPolicy::WorkSession,
        safety_margin_bytes: 1024,
        after_copy_hook: Some(&tamper_hook),
    };

    let err = intake_input_file(&source, &work_inputs, &options, &OsSpaceChecker)
        .expect_err("must reject changed source");
    assert!(matches!(err, IntakeError::SourceChangedDuringCopy { .. }));

    // 确认工作区不留任何成功清单或半成品目录
    let remaining: Vec<_> = fs::read_dir(&work_inputs).unwrap().collect();
    assert!(remaining.is_empty());

    cleanup_dir(&root);
}

#[test]
fn insufficient_disk_space_rejects_intake_before_writing_copy() {
    let root = temp_dir("low_space");
    let work_inputs = root.join("inputs");
    fs::create_dir_all(&root).unwrap();

    let source = root.join("sample.csv");
    fs::write(&source, "sku,qty\n123,10\n").unwrap();

    let low_space = FixedSpaceChecker(100);
    let err = intake_input_file(&source, &work_inputs, &IntakeOptions::default(), &low_space)
        .expect_err("must reject low space");
    assert!(matches!(err, IntakeError::InsufficientDiskSpace { .. }));

    let remaining: Vec<_> = fs::read_dir(&work_inputs).unwrap().collect();
    assert!(remaining.is_empty());

    cleanup_dir(&root);
}

#[test]
fn magic_bytes_detection_does_not_rely_solely_on_file_extension() {
    assert_eq!(
        detect_file_kind_from_prefix(&[0x50, 0x4B, 0x03, 0x04, 0x14, 0x00]),
        DetectedFileKind::XlsxContainer
    );
    assert_eq!(
        detect_file_kind_from_prefix(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1]),
        DetectedFileKind::UnknownBinary
    );
    assert_eq!(
        detect_file_kind_from_prefix("sku,name\n00123,测试".as_bytes()),
        DetectedFileKind::CsvText
    );
}
