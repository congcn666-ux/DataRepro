//! D2-09 报告导出磁盘空间不足保护测试（原件未改且零临时残留）。

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use datarepro_core::contract::FieldType;
use datarepro_core::project::{ProjectMode, RetentionPolicy};
use datarepro_core::report::ReportBuildOptions;
use datarepro_core::rules::{CompareContract, FieldRuleSpec, TextNormalization};
use datarepro_core::tabular::CsvReadOptions;
use datarepro_infra::compare_service::{run_snapshot_compare, SnapshotCompareRequest};
use datarepro_infra::input_intake::SpaceChecker;
use datarepro_infra::project_store::ProjectStore;
use datarepro_infra::report_export::{export_run_report, ReportExportError, ReportExportFormat};
use uuid::Uuid;

struct TinySpaceChecker(u64);

impl SpaceChecker for TinySpaceChecker {
    fn available_bytes(&self, _dir: &Path) -> Result<u64, std::io::Error> {
        Ok(self.0)
    }
}

#[test]
fn insufficient_disk_space_aborts_export_without_touching_existing_or_leaving_tmp_files() {
    let dir = std::env::temp_dir().join(format!("datarepro_d2_09_disk_{}", Uuid::new_v4()));
    fs::create_dir_all(&dir).unwrap();
    let proj_dir = dir.join("proj");
    let out_dir = dir.join("out");
    fs::create_dir_all(&out_dir).unwrap();

    // 在输出目录预先放一个无关的已有旧报告，确保空间不足失败时不被破坏
    let sentinel = out_dir.join("existing_unrelated.html");
    fs::write(&sentinel, "<html>keep me intact</html>").unwrap();

    let (_store, _) = ProjectStore::create(
        &proj_dir,
        "磁盘不足测试",
        ProjectMode::SnapshotOnly,
        RetentionPolicy::WorkSession,
    )
    .unwrap();

    let a = dir.join("a.csv");
    let b = dir.join("b.csv");
    fs::write(&a, "sku\nS1\n").unwrap();
    fs::write(&b, "sku\nS2\n").unwrap();

    let mut map = BTreeMap::new();
    map.insert("sku".into(), "sku".into());
    let contract = CompareContract {
        protocol: 1,
        input_mapping: map.clone(),
        left_mapping: map.clone(),
        right_mapping: map,
        fields: vec![FieldRuleSpec {
            canonical_name: "sku".into(),
            field_type: FieldType::Text,
            text_norm: TextNormalization::default(),
            decimal: None,
            date_format: None,
            null_markers: vec![],
        }],
        business_keys: vec!["sku".into()],
        ignored_fields: vec![],
        allowed_changes: vec![],
        assertions: vec![],
        protected_target_fields: vec![],
    };
    let cpath = dir.join("c.json");
    fs::write(&cpath, serde_json::to_vec(&contract).unwrap()).unwrap();

    let cmp = run_snapshot_compare(&SnapshotCompareRequest {
        project_dir: proj_dir.clone(),
        left_path: a,
        right_path: b,
        contract_path: Some(cpath),
        profile_id: None,
        profile_revision: None,
        baseline_label: "A".into(),
        candidate_label: "B".into(),
        request_reduce: false,
        csv_options: CsvReadOptions::default(),
    })
    .unwrap();

    let (store, _) = ProjectStore::open(&proj_dir).unwrap();
    let err = export_run_report(
        &store,
        &cmp.manifest.run_id,
        &out_dir,
        Some("new_report"),
        ReportExportFormat::Both,
        &ReportBuildOptions::default(),
        &TinySpaceChecker(128),
    )
    .unwrap_err();

    assert!(matches!(
        err,
        ReportExportError::InsufficientDiskSpace { .. }
    ));

    // 确认输出目录仅保留原有文件，没有新文件也没有 .tmp 残留
    let entries: Vec<PathBuf> = fs::read_dir(&out_dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(entries, vec![sentinel.clone()]);
    assert_eq!(
        fs::read_to_string(&sentinel).unwrap(),
        "<html>keep me intact</html>"
    );

    let _ = fs::remove_dir_all(&dir);
}
