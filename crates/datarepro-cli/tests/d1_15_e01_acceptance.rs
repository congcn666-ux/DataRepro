use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use datarepro_core::lifecycle::{RunOutcome, RunStatus};
use datarepro_core::project::ProjectMode;
use datarepro_infra::hash::sha256_file_prefixed;
use datarepro_infra::project_lock::{
    acquire_project_write_lock, recover_stale_runs_and_lock, release_project_write_lock,
    transition_run_state, ProcessLiveness,
};
use datarepro_infra::project_store::ProjectStore;

struct FixedPids(BTreeSet<u32>);
impl ProcessLiveness for FixedPids {
    fn is_process_alive(&self, pid: u32) -> bool {
        self.0.contains(&pid)
    }
}

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_datarepro")
}

fn s1_input_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("tests")
        .join("fixtures")
        .join("synthetic")
        .join("s1")
        .join("s1_input.csv")
}

/// 端到端验收 E01（D1-15）：
/// 首次打开示例、执行预览与全量预检、保存两版规则修订、执行并重启重开旧运行、验证锁恢复与原件字节不变。
#[test]
fn e01_d1_stage_acceptance_revisions_isolation_source_integrity_and_lock_recovery() {
    let work = std::env::temp_dir().join(format!("datarepro_d1_15_e01_{}", std::process::id()));
    let _ = fs::remove_dir_all(&work);
    fs::create_dir_all(&work).unwrap();

    let proj_dir = work.join("demo_project");
    let source = s1_input_path();
    let source_digest_before = sha256_file_prefixed(&source).unwrap();

    // 1. CLI 初始化项目
    let init = Command::new(bin())
        .stdin(Stdio::null())
        .args([
            "project",
            "init",
            "--dir",
            proj_dir.to_str().unwrap(),
            "--name",
            "E01数据底座验收项目",
            "--mode",
            "dual",
            "--json",
        ])
        .output()
        .unwrap();
    assert_eq!(init.status.code(), Some(0));

    // 2. 采样预览 vs 全量扫描：验证第 799 行前导零 00123 仅在全量扫描检出
    let preview = Command::new(bin())
        .stdin(Stdio::null())
        .args(["inspect", "--input", source.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    assert_eq!(preview.status.code(), Some(0));
    let preview_val: serde_json::Value =
        serde_json::from_str(String::from_utf8(preview.stdout).unwrap().trim()).unwrap();
    assert_eq!(preview_val["data"]["scope"]["kind"], "sampled_preview");
    assert_eq!(preview_val["data"]["scope"]["scanned_rows"], 200);
    assert_eq!(
        preview_val["data"]["profile"]["columns"][0]["leading_zero_count"],
        0
    );

    let full = Command::new(bin())
        .stdin(Stdio::null())
        .args([
            "inspect",
            "--input",
            source.to_str().unwrap(),
            "--full",
            "--json",
        ])
        .output()
        .unwrap();
    assert_eq!(full.status.code(), Some(0));
    let full_val: serde_json::Value =
        serde_json::from_str(String::from_utf8(full.stdout).unwrap().trim()).unwrap();
    assert_eq!(full_val["data"]["scope"]["kind"], "full_scan");
    assert_eq!(full_val["data"]["scope"]["scanned_rows"], 1000);
    assert_eq!(
        full_val["data"]["profile"]["columns"][0]["leading_zero_count"],
        1
    );
    assert_eq!(
        full_val["data"]["profile"]["columns"][0]["first_leading_zero_row"],
        799
    );

    // 3. 保存修订 1（不含独立断言）
    let contract_r1 = work.join("contract_r1.json");
    fs::write(
        &contract_r1,
        r#"{
          "protocol": 1,
          "input_mapping": {"sku":"sku","product_name":"product_name","qty":"qty","unit_price":"unit_price","amount":"amount","updated_at":"updated_at"},
          "left_mapping": {"sku":"sku","product_name":"product_name","qty":"qty","unit_price":"unit_price","amount":"amount","updated_at":"updated_at"},
          "right_mapping": {"sku":"sku","product_name":"product_name","qty":"qty","unit_price":"unit_price","amount":"amount","updated_at":"updated_at"},
          "fields": [
            {"canonical_name":"sku","field_type":"text"},
            {"canonical_name":"product_name","field_type":"text"},
            {"canonical_name":"qty","field_type":"integer"},
            {"canonical_name":"unit_price","field_type":"decimal","decimal":{"scale":2,"rounding":"half_up"}},
            {"canonical_name":"amount","field_type":"decimal","decimal":{"scale":2,"rounding":"half_up"}},
            {"canonical_name":"updated_at","field_type":"date_time","date_format":"rfc3339"}
          ],
          "business_keys": ["sku"],
          "ignored_fields": [{"field":"updated_at","reason":"同步时间戳忽略"}]
        }"#,
    )
    .unwrap();

    let save_r1 = Command::new(bin())
        .stdin(Stdio::null())
        .args([
            "inspect",
            "--input",
            source.to_str().unwrap(),
            "--project",
            proj_dir.to_str().unwrap(),
            "--contract",
            contract_r1.to_str().unwrap(),
            "--full",
            "--save-revision",
            "--profile-name",
            "S1商品规则",
            "--reason",
            "修订1基础映射",
            "--json",
        ])
        .output()
        .unwrap();
    assert_eq!(save_r1.status.code(), Some(0));
    let r1_json: serde_json::Value =
        serde_json::from_str(String::from_utf8(save_r1.stdout).unwrap().trim()).unwrap();
    let profile_id = r1_json["data"]["rule_impact_preview"]["saved_revision"]["profile_id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        r1_json["data"]["rule_impact_preview"]["saved_revision"]["revision"],
        1
    );

    // 4. 在项目上登记输入并运行 Run 1（绑定修订 1）
    let (mut store, _) = ProjectStore::open(&proj_dir).unwrap();
    let inp = store
        .register_input_file(&source, "text/csv", None, Some("utf-8"))
        .unwrap();
    let run1 = store
        .create_frozen_run(
            None,
            ProjectMode::DualImport,
            &profile_id,
            1,
            std::slice::from_ref(&inp.input_id),
            Some("sha256:seed-s1"),
            "A",
            "B",
        )
        .unwrap();
    let alive_9001 = FixedPids([9001].into_iter().collect());
    let lease1 =
        acquire_project_write_lock(&mut store, 9001, Some(&run1.run_id), &alive_9001).unwrap();
    transition_run_state(
        &mut store,
        &lease1,
        &run1.run_id,
        RunStatus::Preflight,
        RunOutcome::NotExecuted,
        None,
    )
    .unwrap();
    transition_run_state(
        &mut store,
        &lease1,
        &run1.run_id,
        RunStatus::Running,
        RunOutcome::NotExecuted,
        None,
    )
    .unwrap();
    transition_run_state(
        &mut store,
        &lease1,
        &run1.run_id,
        RunStatus::Publishing,
        RunOutcome::Identical,
        None,
    )
    .unwrap();
    transition_run_state(
        &mut store,
        &lease1,
        &run1.run_id,
        RunStatus::Completed,
        RunOutcome::Identical,
        None,
    )
    .unwrap();
    release_project_write_lock(&mut store, &lease1).unwrap();
    drop(store);

    // 5. 调整规则（新增数量非负与乘积等于合计断言）保存修订 2
    let contract_r2 = work.join("contract_r2.json");
    fs::write(
        &contract_r2,
        r#"{
          "protocol": 1,
          "input_mapping": {"sku":"sku","product_name":"product_name","qty":"qty","unit_price":"unit_price","amount":"amount","updated_at":"updated_at"},
          "left_mapping": {"sku":"sku","product_name":"product_name","qty":"qty","unit_price":"unit_price","amount":"amount","updated_at":"updated_at"},
          "right_mapping": {"sku":"sku","product_name":"product_name","qty":"qty","unit_price":"unit_price","amount":"amount","updated_at":"updated_at"},
          "fields": [
            {"canonical_name":"sku","field_type":"text"},
            {"canonical_name":"product_name","field_type":"text"},
            {"canonical_name":"qty","field_type":"integer"},
            {"canonical_name":"unit_price","field_type":"decimal","decimal":{"scale":2,"rounding":"half_up"}},
            {"canonical_name":"amount","field_type":"decimal","decimal":{"scale":2,"rounding":"half_up","abs_tolerance":"0.01"}},
            {"canonical_name":"updated_at","field_type":"date_time","date_format":"rfc3339"}
          ],
          "business_keys": ["sku"],
          "ignored_fields": [{"field":"updated_at","reason":"同步时间戳忽略"}],
          "assertions": [
            {"rule_id":"qty-non-neg","severity":"blocking","check":{"kind":"range","field":"qty","min":"0"}},
            {"rule_id":"amt-check","severity":"blocking","check":{"kind":"qty_times_price_equals_amount","qty_field":"qty","unit_price_field":"unit_price","amount_field":"amount","tolerance":"0.01"}}
          ]
        }"#,
    )
    .unwrap();

    let save_r2 = Command::new(bin())
        .stdin(Stdio::null())
        .args([
            "inspect",
            "--input",
            source.to_str().unwrap(),
            "--project",
            proj_dir.to_str().unwrap(),
            "--contract",
            contract_r2.to_str().unwrap(),
            "--full",
            "--save-revision",
            "--profile-id",
            &profile_id,
            "--profile-name",
            "S1商品规则",
            "--reason",
            "修订2增加金额与数量断言",
            "--json",
        ])
        .output()
        .unwrap();
    assert_eq!(save_r2.status.code(), Some(0));
    let r2_json: serde_json::Value =
        serde_json::from_str(String::from_utf8(save_r2.stdout).unwrap().trim()).unwrap();
    assert_eq!(
        r2_json["data"]["rule_impact_preview"]["saved_revision"]["revision"],
        2
    );
    assert_eq!(
        r2_json["data"]["rule_impact_preview"]["blocking_assertion_failures"],
        0
    );

    // 6. 创建 Run 2（修订 2）并在 Running 状态模拟进程异常崩溃（不释放锁）
    let (mut store2, _) = ProjectStore::open(&proj_dir).unwrap();
    let run2 = store2
        .create_frozen_run(
            Some(&run1.run_id),
            ProjectMode::DualImport,
            &profile_id,
            2,
            std::slice::from_ref(&inp.input_id),
            Some("sha256:seed-s1"),
            "A",
            "B",
        )
        .unwrap();
    let alive_9002 = FixedPids([9002].into_iter().collect());
    let lease2 =
        acquire_project_write_lock(&mut store2, 9002, Some(&run2.run_id), &alive_9002).unwrap();
    transition_run_state(
        &mut store2,
        &lease2,
        &run2.run_id,
        RunStatus::Preflight,
        RunOutcome::NotExecuted,
        None,
    )
    .unwrap();
    transition_run_state(
        &mut store2,
        &lease2,
        &run2.run_id,
        RunStatus::Running,
        RunOutcome::NotExecuted,
        None,
    )
    .unwrap();
    // 模拟崩溃退出：不释放锁直接关闭连接
    drop(store2);

    // 7. 模拟重启重新打开项目：执行崩溃恢复，回查 Run 1（修订 1）与 Run 2（修订 2）
    let (mut reopened, _) = ProjectStore::open(&proj_dir).unwrap();
    let dead_all = FixedPids(BTreeSet::new());
    let recovery = recover_stale_runs_and_lock(&mut reopened, &dead_all).unwrap();
    assert!(recovery.cleared_stale_lock);
    assert_eq!(recovery.marked_interrupted_runs, vec![run2.run_id.clone()]);

    let loaded_r1 = reopened.get_frozen_run(&run1.run_id).unwrap();
    let loaded_r2 = reopened.get_frozen_run(&run2.run_id).unwrap();
    assert_eq!(loaded_r1.profile_revision, 1);
    assert_eq!(loaded_r1.status, "completed");
    assert_eq!(loaded_r2.profile_revision, 2);
    assert_eq!(loaded_r2.status, "interrupted");

    let rev1 = reopened.get_profile_revision(&profile_id, 1).unwrap();
    let rev2 = reopened.get_profile_revision(&profile_id, 2).unwrap();
    assert_ne!(rev1.digest, rev2.digest);
    assert!(!rev1.config_json.contains("qty-non-neg"));
    assert!(rev2.config_json.contains("qty-non-neg"));

    // 8. 核对源文件 SHA-256 逐字节未变
    assert_eq!(sha256_file_prefixed(&source).unwrap(), source_digest_before);

    drop(reopened);
    let _ = fs::remove_dir_all(&work);
}
