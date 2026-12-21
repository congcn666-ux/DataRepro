use std::fs;
use std::path::PathBuf;

use datarepro_core::project::{ProjectMode, RetentionPolicy};
use datarepro_infra::project_store::{ProjectStore, ProjectStoreError};

fn temp_dir(label: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("datarepro_d1_02_{}_{}", label, std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    dir
}

/// 验收用例 F01-T02：重跑后修改字段映射并保存修订 2 → 重开修订 1 的运行仍读到旧映射。
#[test]
fn f01_t02_saving_revision_2_does_not_mutate_revision_1_run_mapping() {
    let root = temp_dir("f01_t02");
    let src_dir = temp_dir("f01_t02_src");
    fs::create_dir_all(&src_dir).unwrap();
    let csv_path = src_dir.join("products.csv");
    fs::write(&csv_path, "sku,name\n123,Alpha\n00123,Beta\n").unwrap();

    let (mut store, _) = ProjectStore::create(
        &root,
        "规则修订回溯测试",
        ProjectMode::DualImport,
        RetentionPolicy::WorkSession,
    )
    .expect("create project");

    let inp = store
        .register_input_file(&csv_path, "text/csv", None, Some("utf-8"))
        .expect("register input");

    // 修订 1：将 sku 映射到 old_sku_col
    let draft1 = store
        .save_profile_draft(
            None,
            "商品映射规则",
            None,
            None,
            r#"{"field_map":{"left":{"sku":"old_sku_col"}},"keys":["old_sku_col"]}"#,
            "初始映射",
        )
        .expect("save draft 1");
    let rev1 = store
        .freeze_profile_revision(&draft1.draft_id, None)
        .expect("freeze rev 1");
    assert_eq!(rev1.revision, 1);

    let run1 = store
        .create_frozen_run(
            None,
            ProjectMode::DualImport,
            &rev1.profile_id,
            rev1.revision,
            std::slice::from_ref(&inp.input_id),
            Some("sha256:seed-v1"),
            "Version A",
            "Version B",
        )
        .expect("create run 1");

    // 复制 run1 到新草稿并修改映射，冻结为修订 2，再创建子运行 run2
    let cloned = store
        .clone_run_to_draft(&run1.run_id, "修正货号列名为 sku")
        .expect("clone run 1");
    assert_eq!(cloned.reusable_input_ids, vec![inp.input_id.clone()]);
    assert!(cloned.expired_input_ids.is_empty());

    let edited_draft = store
        .save_profile_draft(
            Some(&cloned.draft.draft_id),
            "商品映射规则",
            cloned.draft.base_profile_id.as_deref(),
            cloned.draft.base_revision,
            r#"{"field_map":{"left":{"sku":"sku"}},"keys":["sku"]}"#,
            "改为规范名 sku",
        )
        .expect("update cloned draft");

    let rev2 = store
        .freeze_profile_revision(&edited_draft.draft_id, None)
        .expect("freeze rev 2");
    assert_eq!(rev2.profile_id, rev1.profile_id);
    assert_eq!(rev2.revision, 2);
    assert_ne!(rev2.digest, rev1.digest);

    let run2 = store
        .create_frozen_run(
            Some(&run1.run_id),
            ProjectMode::DualImport,
            &rev2.profile_id,
            rev2.revision,
            std::slice::from_ref(&inp.input_id),
            Some("sha256:seed-v1"),
            "Version A",
            "Version B",
        )
        .expect("create run 2");
    assert_eq!(run2.parent_run_id.as_deref(), Some(run1.run_id.as_str()));

    drop(store);

    // 关闭重开，核对 run1 仍然绑定修订 1 且读到旧映射，run2 读到新映射
    let (reopened, _) = ProjectStore::open(&root).expect("reopen project");
    let loaded_run1 = reopened.get_frozen_run(&run1.run_id).unwrap();
    let loaded_rev1 = reopened
        .get_profile_revision(&loaded_run1.profile_id, loaded_run1.profile_revision)
        .unwrap();
    assert_eq!(loaded_run1.profile_revision, 1);
    assert!(loaded_rev1.config_json.contains("old_sku_col"));

    let loaded_run2 = reopened.get_frozen_run(&run2.run_id).unwrap();
    let loaded_rev2 = reopened
        .get_profile_revision(&loaded_run2.profile_id, loaded_run2.profile_revision)
        .unwrap();
    assert_eq!(loaded_run2.profile_revision, 2);
    assert!(!loaded_rev2.config_json.contains("old_sku_col"));

    drop(reopened);
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&src_dir);
}

#[test]
fn expired_input_rejects_same_name_different_content_and_archive_restores() {
    let root = temp_dir("expire_and_archive");
    let src_dir = temp_dir("expire_and_archive_src");
    fs::create_dir_all(&src_dir).unwrap();
    let original = src_dir.join("orders.csv");
    fs::write(&original, "sku,qty\n123,10\n").unwrap();

    let (mut store, _) = ProjectStore::create(
        &root,
        "过期原件与归档测试",
        ProjectMode::SnapshotOnly,
        RetentionPolicy::WorkSession,
    )
    .unwrap();

    let inp = store
        .register_input_file(&original, "text/csv", None, Some("utf-8"))
        .unwrap();
    let draft = store
        .save_profile_draft(
            None,
            "默认规则",
            None,
            None,
            r#"{"keys":["sku"]}"#,
            "初始化",
        )
        .unwrap();
    let rev = store
        .freeze_profile_revision(&draft.draft_id, None)
        .unwrap();
    let run = store
        .create_frozen_run(
            None,
            ProjectMode::SnapshotOnly,
            &rev.profile_id,
            rev.revision,
            std::slice::from_ref(&inp.input_id),
            None,
            "Left",
            "Right",
        )
        .unwrap();

    // 1. 归档不删除，且可恢复
    assert_eq!(store.list_runs(false).unwrap().len(), 1);
    store.archive_run(&run.run_id).unwrap();
    assert_eq!(store.list_runs(false).unwrap().len(), 0);
    assert_eq!(store.list_runs(true).unwrap().len(), 1);
    store.restore_run(&run.run_id).unwrap();
    assert_eq!(store.list_runs(false).unwrap().len(), 1);

    // 2. 使原件副本过期：克隆运行标出过期原件，直接创建新运行被拒绝
    store.expire_input(&inp.input_id).unwrap();
    let cloned = store
        .clone_run_to_draft(&run.run_id, "重跑检查过期原件")
        .unwrap();
    assert!(cloned.reusable_input_ids.is_empty());
    assert_eq!(cloned.expired_input_ids, vec![inp.input_id.clone()]);

    let unavail = store.create_frozen_run(
        Some(&run.run_id),
        ProjectMode::SnapshotOnly,
        &rev.profile_id,
        rev.revision,
        std::slice::from_ref(&inp.input_id),
        None,
        "Left",
        "Right",
    );
    assert!(matches!(
        unavail,
        Err(ProjectStoreError::InputUnavailable(_))
    ));

    // 3. 用同名但内容不同的文件重选 -> 摘要不匹配，拒绝复用
    let tampered_dir = temp_dir("expire_tampered");
    fs::create_dir_all(&tampered_dir).unwrap();
    let same_name_diff_content = tampered_dir.join("orders.csv");
    fs::write(&same_name_diff_content, "sku,qty\n123,999\n").unwrap();

    let mismatch = store.reverify_expired_input(&inp.input_id, &same_name_diff_content);
    assert!(matches!(
        mismatch,
        Err(ProjectStoreError::InputDigestMismatch { .. })
    ));

    // 4. 用原始字节完全一致的文件重选 -> 校验通过恢复可用
    let restored = store
        .reverify_expired_input(&inp.input_id, &original)
        .expect("matching content must restore input");
    assert!(restored.available);

    drop(store);
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&src_dir);
    let _ = fs::remove_dir_all(&tampered_dir);
}
