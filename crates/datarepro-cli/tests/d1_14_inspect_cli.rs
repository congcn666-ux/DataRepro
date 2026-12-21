use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use datarepro_core::project::{ProjectMode, RetentionPolicy};
use datarepro_infra::project_store::ProjectStore;
use rust_xlsxwriter::Workbook;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_datarepro")
}

fn temp_dir(label: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("datarepro_d1_14_{}_{}", label, std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn inspect_csv_and_xlsx_report_consistent_scope_flags_and_preview_does_not_mutate_project() {
    let work = temp_dir("csv_xlsx_preview");
    let proj_dir = work.join("project");

    // 初始化项目并冻结一个初始修订，用来检验只读预演不改动旧配置
    let (mut store, _) = ProjectStore::create(
        &proj_dir,
        "预演隔离测试",
        ProjectMode::SnapshotOnly,
        RetentionPolicy::WorkSession,
    )
    .unwrap();
    let d1 = store
        .save_profile_draft(None, "旧规则", None, None, r#"{"keys":["sku"]}"#, "基线")
        .unwrap();
    let rev1 = store.freeze_profile_revision(&d1.draft_id, None).unwrap();
    drop(store);

    // 1. 构造 205 行 CSV（第 201 行含前导零 00123）与同内容 XLSX
    let csv_path = work.join("sample.csv");
    let xlsx_path = work.join("sample.xlsx");
    let mut csv_buf = String::from("sku,qty,amount\n");
    let mut wb = Workbook::new();
    let ws = wb.add_worksheet();
    ws.write_string(0, 0, "sku").unwrap();
    ws.write_string(0, 1, "qty").unwrap();
    ws.write_string(0, 2, "amount").unwrap();
    for i in 1..=205u32 {
        let sku = if i == 201 {
            "00123".to_string()
        } else {
            format!("P{i:04}")
        };
        csv_buf.push_str(&format!("{sku},2,20.00\n"));
        ws.write_string(i, 0, &sku).unwrap();
        ws.write_number(i, 1, 2.0).unwrap();
        ws.write_string(i, 2, "20.00").unwrap();
    }
    fs::write(&csv_path, csv_buf).unwrap();
    wb.save(&xlsx_path).unwrap();

    // 合法规则草稿（启用 ascii_case_fold 测试预演，且包含忽略字段与断言）
    let contract_path = work.join("contract.json");
    let contract_json = r#"{
      "protocol": 1,
      "input_mapping": {"sku":"sku","qty":"qty","amount":"amount"},
      "left_mapping": {"sku":"sku","qty":"qty","amount":"amount"},
      "right_mapping": {"sku":"sku","qty":"qty","amount":"amount"},
      "fields": [
        {"canonical_name":"sku","field_type":"text"},
        {"canonical_name":"qty","field_type":"integer"},
        {"canonical_name":"amount","field_type":"decimal","decimal":{"scale":2,"rounding":"half_up"}}
      ],
      "business_keys": ["sku"],
      "ignored_fields": [{"field":"amount","reason":"预演展示忽略范围"}],
      "assertions": [{"rule_id":"req-sku","severity":"blocking","check":{"kind":"required","field":"sku"}}]
    }"#;
    fs::write(&contract_path, contract_json).unwrap();

    // CSV 采样预览 vs XLSX 采样预览：范围标志一致为 sampled_preview (200)
    let csv_preview = Command::new(bin())
        .stdin(Stdio::null())
        .args([
            "inspect",
            "--input",
            csv_path.to_str().unwrap(),
            "--project",
            proj_dir.to_str().unwrap(),
            "--contract",
            contract_path.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert_eq!(csv_preview.status.code(), Some(0));
    assert!(csv_preview.stderr.is_empty());
    let csv_prev_json: serde_json::Value =
        serde_json::from_str(String::from_utf8(csv_preview.stdout).unwrap().trim()).unwrap();
    assert_eq!(csv_prev_json["data"]["scope"]["kind"], "sampled_preview");
    assert_eq!(csv_prev_json["data"]["scope"]["scanned_rows"], 200);
    assert!(csv_prev_json["data"]["rule_impact_preview"]["saved_revision"].is_null());

    let xlsx_preview = Command::new(bin())
        .stdin(Stdio::null())
        .args(["inspect", "--input", xlsx_path.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    assert_eq!(xlsx_preview.status.code(), Some(0));
    let xlsx_prev_json: serde_json::Value =
        serde_json::from_str(String::from_utf8(xlsx_preview.stdout).unwrap().trim()).unwrap();
    assert_eq!(xlsx_prev_json["data"]["scope"]["kind"], "sampled_preview");
    assert_eq!(xlsx_prev_json["data"]["scope"]["scanned_rows"], 200);

    // 全量扫描 --full：CSV 与 XLSX 均为 full_scan (205)
    let xlsx_full = Command::new(bin())
        .stdin(Stdio::null())
        .args([
            "inspect",
            "--input",
            xlsx_path.to_str().unwrap(),
            "--full",
            "--json",
        ])
        .output()
        .unwrap();
    assert_eq!(xlsx_full.status.code(), Some(0));
    let xlsx_full_json: serde_json::Value =
        serde_json::from_str(String::from_utf8(xlsx_full.stdout).unwrap().trim()).unwrap();
    assert_eq!(xlsx_full_json["data"]["scope"]["kind"], "full_scan");
    assert_eq!(xlsx_full_json["data"]["scope"]["scanned_rows"], 205);

    // 确认只读预演未修改项目已有修订，且未偷偷新增修订 2
    let (reopened, _) = ProjectStore::open(&proj_dir).unwrap();
    assert!(reopened.get_profile_revision(&rev1.profile_id, 2).is_err());
    drop(reopened);

    // 显式传 --save-revision 时才冻结新修订
    let save_out = Command::new(bin())
        .stdin(Stdio::null())
        .args([
            "inspect",
            "--input",
            csv_path.to_str().unwrap(),
            "--project",
            proj_dir.to_str().unwrap(),
            "--contract",
            contract_path.to_str().unwrap(),
            "--full",
            "--save-revision",
            "--profile-id",
            &rev1.profile_id,
            "--reason",
            "确认保存修订2",
            "--json",
        ])
        .output()
        .unwrap();
    assert_eq!(save_out.status.code(), Some(0));
    let save_json: serde_json::Value =
        serde_json::from_str(String::from_utf8(save_out.stdout).unwrap().trim()).unwrap();
    assert_eq!(
        save_json["data"]["rule_impact_preview"]["saved_revision"]["revision"],
        2
    );

    let (reopened2, _) = ProjectStore::open(&proj_dir).unwrap();
    assert!(reopened2.get_profile_revision(&rev1.profile_id, 2).is_ok());
    drop(reopened2);
    let _ = fs::remove_dir_all(&work);
}

#[test]
fn inspect_with_unresolved_rule_conflict_returns_exit_code_2_without_hanging() {
    let work = temp_dir("conflict");
    let csv_path = work.join("small.csv");
    fs::write(&csv_path, "sku,amount\n00123,10.00\n").unwrap();

    // 冲突契约：尝试忽略业务键 sku
    let bad_contract = work.join("bad_contract.json");
    fs::write(
        &bad_contract,
        r#"{
          "protocol": 1,
          "left_mapping": {"sku":"sku","amount":"amount"},
          "right_mapping": {"sku":"sku","amount":"amount"},
          "fields": [
            {"canonical_name":"sku","field_type":"text"},
            {"canonical_name":"amount","field_type":"decimal"}
          ],
          "business_keys": ["sku"],
          "ignored_fields": [{"field":"sku","reason":"非法忽略主键"}]
        }"#,
    )
    .unwrap();

    let out = Command::new(bin())
        .stdin(Stdio::null())
        .args([
            "inspect",
            "--input",
            csv_path.to_str().unwrap(),
            "--contract",
            bad_contract.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();

    assert_eq!(out.status.code(), Some(2));
    let stdout = String::from_utf8(out.stdout).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(stdout.trim()).unwrap();
    assert_eq!(parsed["ok"], false);
    assert_eq!(parsed["exit_code"], 2);
    assert!(parsed["summary"]
        .as_str()
        .unwrap()
        .contains("IGNORE_BUSINESS_KEY_FORBIDDEN"));
    assert!(!out.stderr.is_empty());

    let _ = fs::remove_dir_all(&work);
}
