//! D2-10 历史索引筛选、制品存在性校验与清理预览保护测试（覆盖 F15-T03）。

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use datarepro_core::contract::FieldType;
use datarepro_core::lifecycle::RunOutcome;
use datarepro_core::project::{ProjectMode, RetentionPolicy};
use datarepro_core::rules::{CompareContract, FieldRuleSpec, TextNormalization};
use datarepro_core::tabular::CsvReadOptions;
use datarepro_infra::compare_service::{run_snapshot_compare, SnapshotCompareRequest};
use datarepro_infra::history_store::{
    execute_cleanup, preview_cleanup, query_run_history, register_case_artifact_ref, CleanupAction,
    HistoryError, HistoryQueryFilter,
};
use datarepro_infra::project_store::ProjectStore;
use uuid::Uuid;

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("datarepro_d2_10_{tag}_{}", Uuid::new_v4()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// F15-T03 + 清理保护：
/// 1. 按版本标签与结论筛选历史运行；
/// 2. 手工移走运行目录内附件（diffs.sqlite / snapshots.sqlite）后，历史仍可读摘要且明确标缺失、can_replay=false；
/// 3. 归档仅隐藏运行、绝不删除物理文件且可恢复；
/// 4. 清理临时文件只删 .tmp 不伤正式制品；
/// 5. 关联案例唯一副本时，预览标记 blocked 且执行清理直接拒绝，文件完好无损。
#[test]
fn f15_t03_history_filtering_missing_artifact_marking_and_cleanup_protection() {
    let dir = temp_dir("history");
    let proj_dir = dir.join("proj");
    let (initial, _) = ProjectStore::create(
        &proj_dir,
        "D2-10 历史与清理项目",
        ProjectMode::SnapshotOnly,
        RetentionPolicy::WorkSession,
    )
    .unwrap();

    initial
        .connection()
        .execute_batch("PRAGMA query_only=ON")
        .unwrap();
    assert!(query_run_history(&initial, &HistoryQueryFilter::default())
        .unwrap()
        .is_empty());
    assert!(
        !preview_cleanup(&initial, &CleanupAction::RemoveTempFiles)
            .unwrap()
            .deletes_files
    );
    drop(initial);
    let a_csv = dir.join("a.csv");
    let b_same = dir.join("b_same.csv");
    let b_diff = dir.join("b_diff.csv");
    fs::write(&a_csv, "sku,val\nS1,10\n").unwrap();
    fs::write(&b_same, "sku,val\nS1,10\n").unwrap();
    fs::write(&b_diff, "sku,val\nS1,20\n").unwrap();

    let mut map = BTreeMap::new();
    map.insert("sku".into(), "sku".into());
    map.insert("val".into(), "val".into());
    let contract = CompareContract {
        protocol: 1,
        input_mapping: map.clone(),
        left_mapping: map.clone(),
        right_mapping: map,
        fields: vec![
            FieldRuleSpec {
                canonical_name: "sku".into(),
                field_type: FieldType::Text,
                text_norm: TextNormalization::default(),
                decimal: None,
                date_format: None,
                null_markers: vec![],
            },
            FieldRuleSpec {
                canonical_name: "val".into(),
                field_type: FieldType::Text,
                text_norm: TextNormalization::default(),
                decimal: None,
                date_format: None,
                null_markers: vec![],
            },
        ],
        business_keys: vec!["sku".into()],
        ignored_fields: vec![],
        allowed_changes: vec![],
        assertions: vec![],
        protected_target_fields: vec![],
    };
    let cpath = dir.join("contract.json");
    fs::write(&cpath, serde_json::to_vec(&contract).unwrap()).unwrap();

    let run_ok = run_snapshot_compare(&SnapshotCompareRequest {
        project_dir: proj_dir.clone(),
        left_path: a_csv.clone(),
        right_path: b_same,
        contract_path: Some(cpath.clone()),
        profile_id: None,
        profile_revision: None,
        baseline_label: "v1.0".into(),
        candidate_label: "v1.1-ok".into(),
        request_reduce: false,
        csv_options: CsvReadOptions::default(),
    })
    .unwrap();

    let run_diff = run_snapshot_compare(&SnapshotCompareRequest {
        project_dir: proj_dir.clone(),
        left_path: a_csv,
        right_path: b_diff,
        contract_path: Some(cpath),
        profile_id: None,
        profile_revision: None,
        baseline_label: "v1.0".into(),
        candidate_label: "v2.0-bug".into(),
        request_reduce: false,
        csv_options: CsvReadOptions::default(),
    })
    .unwrap();

    let (store, _) = ProjectStore::open(&proj_dir).unwrap();

    for (id, timestamp) in [
        (&run_ok.manifest.run_id, "2026-12-22T08:00:00+08:00"),
        (&run_diff.manifest.run_id, "2026-12-22T00:00:00.000001Z"),
    ] {
        store
            .connection()
            .execute(
                "UPDATE runs SET created_at=?1 WHERE run_id=?2",
                [timestamp, id],
            )
            .unwrap();
    }
    let at_midnight = HistoryQueryFilter {
        created_after: Some("2026-12-22T00:00:00Z".into()),
        created_before: Some("2026-12-22T00:00:00Z".into()),
        ..Default::default()
    };
    let exact = query_run_history(&store, &at_midnight).unwrap();
    assert_eq!(exact.len(), 1);
    assert_eq!(exact[0].run_id, run_ok.manifest.run_id);
    assert!(query_run_history(
        &store,
        &HistoryQueryFilter {
            created_after: Some("invalid".into()),
            ..Default::default()
        }
    )
    .is_err());
    assert!(query_run_history(
        &store,
        &HistoryQueryFilter {
            version_label: Some("%".into()),
            ..Default::default()
        }
    )
    .unwrap()
    .is_empty());

    // 1. 按版本标签与结论筛选
    let all = query_run_history(&store, &HistoryQueryFilter::default()).unwrap();
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].run_id, run_diff.manifest.run_id);

    let only_diff = query_run_history(
        &store,
        &HistoryQueryFilter {
            outcome: Some(RunOutcome::UnapprovedDifferences),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(only_diff.len(), 1);
    assert_eq!(only_diff[0].run_id, run_diff.manifest.run_id);

    let by_ver = query_run_history(
        &store,
        &HistoryQueryFilter {
            version_label: Some("v1.1-ok".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(by_ver.len(), 1);
    assert_eq!(by_ver[0].run_id, run_ok.manifest.run_id);

    // 2. F15-T03：手工移走 run_ok 的 diffs.sqlite 与 snapshot_left_manifest.json，历史仍可读摘要且明确标缺失
    let ok_run_dir = proj_dir.join("runs").join(&run_ok.manifest.run_id);
    fs::remove_file(ok_run_dir.join("diffs.sqlite")).unwrap();
    fs::remove_file(ok_run_dir.join("snapshot_left_manifest.json")).unwrap();

    let reopened = ProjectStore::open(&proj_dir).unwrap().0;
    let after_missing = query_run_history(
        &reopened,
        &HistoryQueryFilter {
            version_label: Some("v1.1-ok".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(after_missing.len(), 1);
    assert_eq!(after_missing[0].outcome, "identical");
    assert!(!after_missing[0].can_replay);
    assert!(
        after_missing[0]
            .missing_artifacts
            .iter()
            .any(|p| p.ends_with("diffs.sqlite")),
        "应明确标出缺失的 diffs.sqlite: {:?}",
        after_missing[0].missing_artifacts
    );
    assert!(
        after_missing[0]
            .missing_artifacts
            .iter()
            .any(|p| p.ends_with("snapshot_left_manifest.json")),
        "应明确标出缺失的快照清单"
    );

    // 3. 归档不删文件，默认查询隐藏、include_archived=true 可见，并可恢复
    let archive_act = CleanupAction::ArchiveRun {
        run_id: run_ok.manifest.run_id.clone(),
    };
    let arch_prev = preview_cleanup(&reopened, &archive_act).unwrap();
    assert!(!arch_prev.deletes_files);
    assert_eq!(arch_prev.reclaimable_bytes, 0);
    execute_cleanup(&reopened, &archive_act).unwrap();
    assert!(
        ok_run_dir.join("compare_manifest.json").exists(),
        "归档操作绝不得删除物理文件"
    );
    assert_eq!(
        query_run_history(&reopened, &HistoryQueryFilter::default())
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        query_run_history(
            &reopened,
            &HistoryQueryFilter {
                include_archived: true,
                ..Default::default()
            }
        )
        .unwrap()
        .len(),
        2
    );
    reopened.restore_run(&run_ok.manifest.run_id).unwrap();

    // 4. 清理临时文件：只删 .tmp，不动正式文件
    let stray_tmp = proj_dir
        .join("runs")
        .join(&run_diff.manifest.run_id)
        .join("compare_manifest.json.tmp");
    let attachment = proj_dir.join("inputs").join("source.tmp");
    fs::create_dir_all(attachment.parent().unwrap()).unwrap();
    fs::write(&attachment, "original").unwrap();
    let unrelated = stray_tmp.with_file_name("notes.tmp");
    fs::write(&unrelated, "notes").unwrap();
    fs::write(&stray_tmp, "partial").unwrap();
    let tmp_prev = preview_cleanup(&reopened, &CleanupAction::RemoveTempFiles).unwrap();
    assert_eq!(tmp_prev.affected_paths.len(), 1);
    let tmp_exec = execute_cleanup(&reopened, &CleanupAction::RemoveTempFiles).unwrap();
    assert_eq!(tmp_exec.removed_paths.len(), 1);
    assert!(!stray_tmp.exists());
    assert_eq!(tmp_exec.reclaimed_bytes, 7);
    assert!(attachment.is_file() && unrelated.is_file());
    assert!(proj_dir
        .join("runs")
        .join(&run_diff.manifest.run_id)
        .join("diffs.sqlite")
        .exists());

    // 5. 案例唯一副本保护：为 run_diff 登记唯一案例引用后，预览 blocked=true 且执行清理强拒绝
    register_case_artifact_ref(
        &reopened,
        "case_001",
        &run_diff.manifest.run_id,
        &format!("runs/{}/snapshots.sqlite", run_diff.manifest.run_id),
        true,
    )
    .unwrap();
    let purge_act = CleanupAction::PurgeRunArtifacts {
        run_id: run_diff.manifest.run_id.clone(),
    };
    fs::write(&stray_tmp, "protected").unwrap();
    assert!(execute_cleanup(&reopened, &CleanupAction::RemoveTempFiles)
        .unwrap()
        .removed_paths
        .is_empty());
    assert!(stray_tmp.is_file());
    let purge_prev = preview_cleanup(&reopened, &purge_act).unwrap();
    assert!(purge_prev.blocked);
    assert_eq!(purge_prev.referenced_case_ids, vec!["case_001".to_string()]);

    let err = execute_cleanup(&reopened, &purge_act).unwrap_err();
    assert!(matches!(err, HistoryError::ProtectedByCaseReference { .. }));
    assert!(
        proj_dir
            .join("runs")
            .join(&run_diff.manifest.run_id)
            .join("snapshots.sqlite")
            .exists(),
        "受案例唯一副本保护的制品文件不可被删除"
    );

    // 解除唯一副本标记（改为已有独立案例副本）后允许清理重型数据库，但仍保留清单摘要
    register_case_artifact_ref(
        &reopened,
        "case_001",
        &run_diff.manifest.run_id,
        &format!("runs/{}/snapshots.sqlite", run_diff.manifest.run_id),
        false,
    )
    .unwrap();
    let purge_exec = execute_cleanup(&reopened, &purge_act).unwrap();
    assert!(!purge_exec.removed_paths.is_empty());
    assert!(proj_dir
        .join("runs")
        .join(&run_diff.manifest.run_id)
        .join("compare_manifest.json")
        .exists());

    drop(reopened);
    drop(store);
    let (final_store, _) = ProjectStore::open(&proj_dir).unwrap();
    let final_rows = query_run_history(&final_store, &HistoryQueryFilter::default()).unwrap();
    assert_eq!(final_rows.len(), 2);
    assert_eq!(
        final_rows[0].total_diff_items,
        Some(run_diff.manifest.total_diff_items)
    );
    assert!(!final_rows[0].can_replay);
    assert!(final_rows[0]
        .missing_artifacts
        .iter()
        .any(|p| p.ends_with("snapshots.sqlite")));
    drop(final_store);
    fs::remove_dir_all(&dir).unwrap();
}
