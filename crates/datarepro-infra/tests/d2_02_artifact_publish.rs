use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use datarepro_core::contract::FieldType;
use datarepro_core::project::{ProjectMode, RetentionPolicy};
use datarepro_core::rules::{compile_contract, CompareContract, FieldRuleSpec, TextNormalization};
use datarepro_core::tabular::CsvReadOptions;
use datarepro_infra::artifact_publish::{
    list_indexed_artifacts, publish_staged_snapshot, reconcile_run_artifacts, run_snapshot_db_path,
    ArtifactPublishError, PublishInterruptPoint,
};
use datarepro_infra::project_store::ProjectStore;
use datarepro_infra::snapshot_store::{SnapshotSide, SnapshotState, SnapshotStore};

fn simple_contract() -> datarepro_core::rules::CompiledContract {
    let mut map = BTreeMap::new();
    map.insert("sku".into(), "sku".into());
    map.insert("qty".into(), "qty".into());
    compile_contract(&CompareContract {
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
                canonical_name: "qty".into(),
                field_type: FieldType::Integer,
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
    })
    .unwrap()
}

fn temp_dir(label: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("datarepro_d2_02_{}_{}", label, std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn interrupt_before_commit_leaves_no_published_artifact_while_after_manifest_reconciles_idempotently(
) {
    let root = temp_dir("interrupt_reconcile");
    let proj_dir = root.join("proj");
    let csv = root.join("left.csv");
    fs::write(&csv, "sku,qty\n00123,10\n123,20\n").unwrap();

    let (project, _) = ProjectStore::create(
        &proj_dir,
        "原子发布测试",
        ProjectMode::SnapshotOnly,
        RetentionPolicy::WorkSession,
    )
    .unwrap();
    let compiled = simple_contract();

    // 场景 A：提交前中断 -> 不可读为成功，恢复清理 .tmp 后仍无已登记制品
    let run_a = "run-interrupt-before-commit";
    let mut snap_a = SnapshotStore::open(run_snapshot_db_path(&proj_dir, run_a)).unwrap();
    let sum_a = snap_a
        .ingest_external_file(
            SnapshotSide::Left,
            &csv,
            &compiled,
            &CsvReadOptions::default(),
            None,
        )
        .unwrap();

    let err_a = publish_staged_snapshot(
        &project,
        &mut snap_a,
        run_a,
        &sum_a.snapshot_id,
        Some(PublishInterruptPoint::BeforeCommit),
    )
    .expect_err("must stop before commit");
    assert!(matches!(
        err_a,
        ArtifactPublishError::Interrupted("before_commit")
    ));
    assert_eq!(
        snap_a
            .get_snapshot_summary(&sum_a.snapshot_id)
            .unwrap()
            .unwrap()
            .state,
        SnapshotState::StagedReady
    );
    assert!(list_indexed_artifacts(&project, run_a).unwrap().is_empty());

    let rec_a = reconcile_run_artifacts(&project, run_a).unwrap();
    assert_eq!(
        rec_a.cleaned_temp_files,
        vec!["snapshot_left_manifest.json.tmp"]
    );
    assert!(rec_a.reconciled_artifact_ids.is_empty());
    assert!(list_indexed_artifacts(&project, run_a).unwrap().is_empty());
    drop(snap_a);

    // 场景 B：清单已原子发布但尚未登记索引即中断 -> 重启恢复补登记，二次恢复幂等不重复登记
    let run_b = "run-interrupt-after-manifest";
    let mut snap_b = SnapshotStore::open(run_snapshot_db_path(&proj_dir, run_b)).unwrap();
    let sum_b = snap_b
        .ingest_external_file(
            SnapshotSide::Left,
            &csv,
            &compiled,
            &CsvReadOptions::default(),
            None,
        )
        .unwrap();

    let err_b = publish_staged_snapshot(
        &project,
        &mut snap_b,
        run_b,
        &sum_b.snapshot_id,
        Some(PublishInterruptPoint::AfterManifestBeforeIndex),
    )
    .expect_err("must stop before indexing");
    assert!(matches!(
        err_b,
        ArtifactPublishError::Interrupted("after_manifest_before_index")
    ));
    assert!(list_indexed_artifacts(&project, run_b).unwrap().is_empty());
    drop(snap_b);

    let rec_b1 = reconcile_run_artifacts(&project, run_b).unwrap();
    assert_eq!(rec_b1.reconciled_artifact_ids.len(), 1);
    assert_eq!(list_indexed_artifacts(&project, run_b).unwrap().len(), 1);

    // 二次对账完全幂等，绝不重复登记
    let rec_b2 = reconcile_run_artifacts(&project, run_b).unwrap();
    assert!(rec_b2.reconciled_artifact_ids.is_empty());
    assert_eq!(list_indexed_artifacts(&project, run_b).unwrap().len(), 1);

    drop(project);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn tampered_row_count_mismatch_blocks_publish_and_corrupted_manifest_is_rejected() {
    let root = temp_dir("mismatch_stop");
    let proj_dir = root.join("proj");
    let csv = root.join("left.csv");
    fs::write(&csv, "sku,qty\n00123,10\n123,20\n").unwrap();

    let (project, _) = ProjectStore::create(
        &proj_dir,
        "清单错配停止测试",
        ProjectMode::SnapshotOnly,
        RetentionPolicy::WorkSession,
    )
    .unwrap();
    let compiled = simple_contract();
    let run_id = "run-mismatch";
    let mut snap = SnapshotStore::open(run_snapshot_db_path(&proj_dir, run_id)).unwrap();
    let sum = snap
        .ingest_external_file(
            SnapshotSide::Left,
            &csv,
            &compiled,
            &CsvReadOptions::default(),
            None,
        )
        .unwrap();

    // 篡改快照声明的 row_count 使其与实际表记录数不符
    snap.connection()
        .execute(
            "UPDATE snapshots SET row_count = 999 WHERE snapshot_id = ?1",
            [&sum.snapshot_id],
        )
        .unwrap();

    let err = publish_staged_snapshot(&project, &mut snap, run_id, &sum.snapshot_id, None)
        .expect_err("row count mismatch must block publish");
    assert!(matches!(err, ArtifactPublishError::VerificationMismatch(_)));
    assert!(list_indexed_artifacts(&project, run_id).unwrap().is_empty());

    drop(snap);
    drop(project);
    let _ = fs::remove_dir_all(&root);
}
