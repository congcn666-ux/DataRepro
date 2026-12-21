//! D2-08 统一报告摘要模型与默认遮盖集成测试（覆盖 F15-T01）。

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use datarepro_core::contract::FieldType;
use datarepro_core::diff::DiffKind;
use datarepro_core::project::{ProjectMode, RetentionPolicy};
use datarepro_core::report::{sanitize_text_remove_paths, ReportBuildOptions};
use datarepro_core::rules::{
    AllowedChangeRule, CompareContract, DecimalSpec, FieldRuleSpec, RoundingMode, TextNormalization,
};
use datarepro_core::tabular::CsvReadOptions;
use datarepro_infra::compare_service::{run_snapshot_compare, SnapshotCompareRequest};
use datarepro_infra::project_store::ProjectStore;
use datarepro_infra::report_builder::build_report_summary_for_run;
use uuid::Uuid;

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("datarepro_d2_08_{tag}_{}", Uuid::new_v4()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// F15-T01：导入含独特敏感测试标记的货号、原值、绝对路径与失败诊断，
/// 逐项扫描默认序列化模型，确认零原文泄露，且同一键在主预览与允许变化区映射为同一报告内编号。
#[test]
fn f15_t01_default_masked_report_leaks_no_canary_sku_values_paths_or_raw_diagnostics() {
    let dir = temp_dir("f15_t01");
    let proj_dir = dir.join("project_SECRET_OWNER_CANARY");
    let (_store, _) = ProjectStore::create(
        &proj_dir,
        "遮盖测试项目",
        ProjectMode::SnapshotOnly,
        RetentionPolicy::WorkSession,
    )
    .unwrap();

    // 刻意在文件名、目录名、货号和字段值中埋入多个独一无二的敏感测试标记
    let secret_dir = dir.join("ConfidentialClient_CANARY_DIR");
    fs::create_dir_all(&secret_dir).unwrap();
    let left_csv = secret_dir.join("CANARY_LEFT_EXPORT.csv");
    let right_csv = secret_dir.join("CANARY_RIGHT_EXPORT.csv");

    let canary_sku_1 = "CANARY-SKU-987654";
    let canary_sku_2 = "CANARY-SKU-112233";
    let canary_name_old = "CANARY-OLD-SECRET-WIDGET";
    let canary_name_new = "CANARY-NEW-SECRET-WIDGET";
    let canary_amount_old = "88888.11";
    let canary_amount_new = "99999.22";

    fs::write(
        &left_csv,
        format!(
            "sku,product_name,amount\n\
             {canary_sku_1},{canary_name_old},{canary_amount_old}\n\
             {canary_sku_2},NormalItem,10.00\n"
        ),
    )
    .unwrap();
    fs::write(
        &right_csv,
        format!(
            "sku,product_name,amount\n\
             {canary_sku_1},{canary_name_new},{canary_amount_new}\n"
        ),
    )
    .unwrap();

    let mut map = BTreeMap::new();
    for c in ["sku", "product_name", "amount"] {
        map.insert(c.to_string(), c.to_string());
    }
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
                canonical_name: "product_name".into(),
                field_type: FieldType::Text,
                text_norm: TextNormalization::default(),
                decimal: None,
                date_format: None,
                null_markers: vec![],
            },
            FieldRuleSpec {
                canonical_name: "amount".into(),
                field_type: FieldType::Decimal,
                text_norm: TextNormalization::default(),
                decimal: Some(DecimalSpec {
                    scale: 2,
                    rounding: RoundingMode::HalfUp,
                    abs_tolerance: None,
                }),
                date_format: None,
                null_markers: vec![],
            },
        ],
        business_keys: vec!["sku".into()],
        ignored_fields: vec![],
        allowed_changes: vec![AllowedChangeRule {
            rule_id: "allow_name_change".into(),
            field: "product_name".into(),
            reason: "已批准名称调整".into(),
            revision: 1,
            key_scope: None,
        }],
        assertions: vec![],
        protected_target_fields: vec![],
    };
    let contract_path = dir.join("contract.json");
    fs::write(
        &contract_path,
        serde_json::to_vec_pretty(&contract).unwrap(),
    )
    .unwrap();

    let res = run_snapshot_compare(&SnapshotCompareRequest {
        project_dir: proj_dir.clone(),
        left_path: left_csv.clone(),
        right_path: right_csv.clone(),
        contract_path: Some(contract_path.clone()),
        profile_id: None,
        profile_revision: None,
        baseline_label: "v1.0".into(),
        candidate_label: "v2.0".into(),
        request_reduce: false,
        csv_options: CsvReadOptions::default(),
    })
    .unwrap();

    let (store, _) = ProjectStore::open(&proj_dir).unwrap();
    let default_model =
        build_report_summary_for_run(&store, &res.manifest.run_id, &ReportBuildOptions::default())
            .unwrap();

    assert!(default_model.masking_applied);
    assert!(!default_model.includes_raw_values);
    assert!(!default_model.includes_raw_attachments);

    // 序列化整份默认模型，做全字段敏感标记扫描（F15-T01）
    let dumped = serde_json::to_string(&default_model).unwrap();
    for forbidden in [
        canary_sku_1,
        canary_sku_2,
        canary_name_old,
        canary_name_new,
        canary_amount_old,
        canary_amount_new,
        "ConfidentialClient_CANARY_DIR",
        "CANARY_LEFT_EXPORT.csv",
        "CANARY_RIGHT_EXPORT.csv",
        "project_SECRET_OWNER_CANARY",
        &proj_dir.to_string_lossy(),
        &left_csv.to_string_lossy(),
    ] {
        assert!(
            !dumped.contains(forbidden),
            "默认报告模型意外泄露敏感原文 `{forbidden}`:\n{dumped}"
        );
    }

    // 验证同一业务键（canary_sku_1）在未批准修改（amount）与允许变化（product_name）中共享同一个报告内编号
    let modified_item = default_model
        .preview_items
        .iter()
        .find(|i| i.kind == DiffKind::Modified && i.field.as_deref() == Some("amount"))
        .expect("应包含 amount 修改项");
    let allowed_in_main = default_model
        .preview_items
        .iter()
        .find(|i| i.kind == DiffKind::AllowedChange && i.field.as_deref() == Some("product_name"))
        .expect("主预览应包含 product_name 允许项");
    let allowed_in_section = default_model
        .allowed_items_preview
        .first()
        .expect("允许项分段应包含 product_name");

    assert_eq!(modified_item.key_alias, allowed_in_main.key_alias);
    assert_eq!(modified_item.key_alias, allowed_in_section.key_alias);
    assert!(modified_item.key_alias.starts_with("KEY-"));
    assert_eq!(modified_item.left_display.as_deref(), Some("[已遮盖]"));
    assert_eq!(modified_item.right_display.as_deref(), Some("[已遮盖]"));

    // 验证失败侧诊断同样在默认模型中不泄露路径与原始文件细节
    let broken_csv = secret_dir.join("BROKEN_CANARY_DIAG.csv");
    fs::write(&broken_csv, "").unwrap();
    let failed_res = run_snapshot_compare(&SnapshotCompareRequest {
        project_dir: proj_dir.clone(),
        left_path: left_csv,
        right_path: broken_csv,
        contract_path: Some(contract_path),
        profile_id: None,
        profile_revision: None,
        baseline_label: "v1.0".into(),
        candidate_label: "v2.0-broken".into(),
        request_reduce: false,
        csv_options: CsvReadOptions::default(),
    })
    .unwrap();

    let failed_model = build_report_summary_for_run(
        &store,
        &failed_res.manifest.run_id,
        &ReportBuildOptions::default(),
    )
    .unwrap();
    let failed_dump = serde_json::to_string(&failed_model).unwrap();
    assert!(!failed_dump.contains("BROKEN_CANARY_DIAG"));
    assert!(!failed_dump.contains("ConfidentialClient_CANARY_DIR"));
    assert_eq!(failed_model.diagnostics.len(), 1);
    assert_eq!(failed_model.diagnostics[0].side, "right");
    assert!(failed_model.summary.is_none());

    // 路径清洗辅助函数对 Windows、UNC 与 POSIX 路径均生效
    let cleaned = sanitize_text_remove_paths(
        r"失败于 C:\Users\Alice\secret.csv 以及 \\corp-nas\share\a.xlsx 和 /home/bob/data.csv (比例 1/2)",
    );
    assert!(!cleaned.contains("Alice"));
    assert!(!cleaned.contains("corp-nas"));
    assert!(!cleaned.contains("/home/bob"));
    assert!(cleaned.contains("1/2"));

    let _ = fs::remove_dir_all(&dir);
}
