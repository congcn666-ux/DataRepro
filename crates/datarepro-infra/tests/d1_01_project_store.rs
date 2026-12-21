use std::fs;
use std::path::PathBuf;

use datarepro_core::project::{ProjectMode, RetentionPolicy};
use datarepro_infra::project_store::{MigrationStep, ProjectStore, ProjectStoreError};

fn temp_dir(label: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("datarepro_d1_01_{}_{}", label, std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    dir
}

/// 验收用例 F01-T01：两个同名项目位于不同目录 → 独立 ID，运行与历史互不串用。
#[test]
fn f01_t01_same_name_projects_in_different_dirs_are_isolated() {
    let root_a = temp_dir("same_name_a");
    let root_b = temp_dir("same_name_b");

    let (store_a, meta_a) = ProjectStore::create(
        &root_a,
        "库存导入对照",
        ProjectMode::DualImport,
        RetentionPolicy::WorkSession,
    )
    .expect("create project A");

    let (store_b, meta_b) = ProjectStore::create(
        &root_b,
        "库存导入对照",
        ProjectMode::SnapshotOnly,
        RetentionPolicy::KeepUntilCleaned,
    )
    .expect("create project B");

    assert_eq!(meta_a.name, meta_b.name);
    assert_ne!(meta_a.project_id, meta_b.project_id);

    store_a
        .insert_run_summary(
            "run-a-001",
            None,
            ProjectMode::DualImport,
            "completed",
            "diff_found",
        )
        .expect("insert run in A");
    store_b
        .insert_run_summary(
            "run-b-001",
            None,
            ProjectMode::SnapshotOnly,
            "completed",
            "identical",
        )
        .expect("insert run in B");
    store_b
        .insert_run_summary(
            "run-b-002",
            None,
            ProjectMode::SnapshotOnly,
            "completed",
            "identical",
        )
        .expect("insert second run in B");

    drop(store_a);
    drop(store_b);

    // 分别重新打开，验证历史严格隔离且互不可见
    let (reopened_a, r_meta_a) = ProjectStore::open(&root_a).expect("reopen A");
    let (reopened_b, r_meta_b) = ProjectStore::open(&root_b).expect("reopen B");

    assert_eq!(r_meta_a.project_id, meta_a.project_id);
    assert_eq!(r_meta_b.project_id, meta_b.project_id);

    let runs_a = reopened_a.list_runs(true).expect("list A");
    let runs_b = reopened_b.list_runs(true).expect("list B");
    assert_eq!(runs_a.len(), 1);
    assert_eq!(runs_a[0].run_id, "run-a-001");
    assert_eq!(runs_b.len(), 2);
    assert_eq!(runs_b[0].run_id, "run-b-001");
    assert_eq!(runs_b[1].run_id, "run-b-002");

    drop(reopened_a);
    drop(reopened_b);
    let _ = fs::remove_dir_all(&root_a);
    let _ = fs::remove_dir_all(&root_b);
}

#[test]
fn non_empty_foreign_directory_is_rejected_without_touching_existing_files() {
    let dir = temp_dir("foreign_dir");
    fs::create_dir_all(&dir).unwrap();
    let foreign_file = dir.join("important_user_notes.txt");
    fs::write(&foreign_file, b"DO NOT OVERWRITE").unwrap();

    let err = ProjectStore::create(
        &dir,
        "尝试覆盖陌生目录",
        ProjectMode::SnapshotOnly,
        RetentionPolicy::WorkSession,
    )
    .err()
    .expect("must reject foreign non-empty dir");

    assert!(matches!(
        err,
        ProjectStoreError::ForeignNonEmptyDirectory(_)
    ));
    // 陌生文件内容丝毫未变，也没有生成 project.sqlite
    assert_eq!(fs::read(&foreign_file).unwrap(), b"DO NOT OVERWRITE");
    assert!(!dir.join("project.sqlite").exists());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn failed_migration_creates_backup_rolls_back_and_keeps_old_data_readable() {
    let dir = temp_dir("migration_rollback");
    let (mut store, meta) = ProjectStore::create(
        &dir,
        "迁移回滚测试",
        ProjectMode::DualImport,
        RetentionPolicy::WorkSession,
    )
    .expect("create project");

    store
        .insert_run_summary(
            "run-before-mig",
            None,
            ProjectMode::DualImport,
            "completed",
            "identical",
        )
        .expect("insert baseline run");
    assert_eq!(store.list_runs(true).unwrap().len(), 1);

    // 注入迁移中途失败：先建表再主动返回错误，模拟中途崩溃/SQL失败
    let failing_step = MigrationStep {
        from_version: 1,
        to_version: 2,
        description: "simulated failing v2 migration",
        apply: Box::new(|tx| {
            tx.execute_batch("CREATE TABLE temp_v2_only (id INTEGER PRIMARY KEY);")
                .map_err(|e| e.to_string())?;
            Err("injected migration failure after partial DDL".to_string())
        }),
    };

    let err = store
        .apply_migration(&failing_step)
        .expect_err("injected migration must fail");
    let ProjectStoreError::MigrationFailed { backup_path, .. } = err else {
        panic!("expected MigrationFailed, got {err:?}");
    };
    assert!(backup_path.exists(), "迁移前备份文件必须存在");
    drop(store);

    // 用旧版 v1 重新打开项目，验证数据完整可读且未残留半成品表
    let (reopened, r_meta) = ProjectStore::open(&dir).expect("reopen after failed migration");
    assert_eq!(r_meta.project_id, meta.project_id);
    assert_eq!(r_meta.schema_version, 1);
    let runs = reopened.list_runs(true).expect("list runs after rollback");
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].run_id, "run-before-mig");

    // 确认半成品表已被事务回滚
    let temp_table_count: i64 = reopened
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='temp_v2_only'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(temp_table_count, 0);

    drop(reopened);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn future_schema_version_is_rejected_on_open() {
    let dir = temp_dir("future_schema");
    let (store, _) = ProjectStore::create(
        &dir,
        "高版本拒绝测试",
        ProjectMode::SnapshotOnly,
        RetentionPolicy::WorkSession,
    )
    .expect("create project");
    store
        .connection()
        .pragma_update(None, "user_version", 99u32)
        .unwrap();
    drop(store);

    let err = ProjectStore::open(&dir)
        .err()
        .expect("future version must be rejected");
    assert!(matches!(
        err,
        ProjectStoreError::UnsupportedSchemaVersion {
            found: 99,
            supported: 1
        }
    ));

    let _ = fs::remove_dir_all(&dir);
}
