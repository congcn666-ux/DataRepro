//! D7-02：一致替换并重建纯数据文件（F12-T01）。
//! 仅使用合成标记，不登记真实映射。

use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::PathBuf;
use std::time::SystemTime;

use datarepro_core::contract::FieldType;
use datarepro_core::diff::DiffKind;
use datarepro_core::rules::{
    CompareContract, DecimalSpec, FieldRuleSpec, IgnoredFieldRule, RoundingMode, TextNormalization,
};
use datarepro_core::tabular::CsvReadOptions;
use datarepro_core::target::{FrozenTarget, TargetBinding, TargetCondition};
use datarepro_infra::csv_reader::CsvStreamReader;
use datarepro_infra::hash::sha256_file_prefixed;
use datarepro_infra::sanitize_copy::{
    audit_delivery_bundle, build_sanitized_copy, SanitizeCopyError, SanitizeCopyRequest,
};
use datarepro_infra::xlsx_reader::read_xlsx_rows;
use rust_xlsxwriter::{DocProperties, Workbook};

fn temp_dir(tag: &str) -> PathBuf {
    let nonce = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("d7-02-{tag}-{}-{nonce}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn contract() -> CompareContract {
    let mut map = BTreeMap::new();
    for col in [
        "sku",
        "customer_name",
        "qty",
        "unit_price",
        "amount",
        "updated_at",
    ] {
        map.insert(col.to_string(), col.to_string());
    }
    let field = |name: &str, field_type: FieldType, decimal: Option<DecimalSpec>| FieldRuleSpec {
        canonical_name: name.into(),
        field_type,
        text_norm: TextNormalization::default(),
        decimal,
        date_format: None,
        null_markers: vec!["NULL".into()],
    };
    let dec = Some(DecimalSpec {
        scale: 2,
        rounding: RoundingMode::HalfUp,
        abs_tolerance: None,
    });
    CompareContract {
        protocol: 1,
        input_mapping: map.clone(),
        left_mapping: map.clone(),
        right_mapping: map,
        fields: vec![
            field("sku", FieldType::Text, None),
            field("customer_name", FieldType::Text, None),
            field("qty", FieldType::Integer, None),
            field("unit_price", FieldType::Decimal, dec.clone()),
            field("amount", FieldType::Decimal, dec),
            field("updated_at", FieldType::Text, None),
        ],
        business_keys: vec!["sku".into()],
        ignored_fields: vec![IgnoredFieldRule {
            field: "updated_at".into(),
            reason: "时间戳可忽略".into(),
        }],
        allowed_changes: vec![],
        assertions: vec![],
        protected_target_fields: vec!["amount".into()],
    }
}

fn target() -> FrozenTarget {
    FrozenTarget {
        binding: TargetBinding {
            profile_digest: "sha256:p".into(),
            seed_digest: "sha256:s".into(),
        },
        conditions: vec![TargetCondition {
            kind: DiffKind::Modified,
            key_token: "1;T:3:123".into(),
            field: Some("amount".into()),
            left_canonical_value: Some("D:100.00".into()),
            right_canonical_value: Some("D:350.00".into()),
        }],
    }
}

#[test]
fn f12_t01_consistent_customer_replacement_preserves_nulls_and_original_and_no_mapping_exported() {
    let dir = temp_dir("csv");
    let orig = dir.join("sample.csv");
    let bundle = dir.join("bundle");
    fs::create_dir(&bundle).unwrap();
    let out = bundle.join("sanitized.csv");

    // 合成客户标记 SYN_CUST_ALPHA 出现两次，另含空串与 NULL 标记
    fs::write(
        &orig,
        concat!(
            "sku,customer_name,qty,unit_price,amount,updated_at\n",
            "123,SYN_CUST_ALPHA,10,10.00,100.00,2026-12-01T10:00:00Z\n",
            "00123,SYN_CUST_ALPHA,25,10.00,250.00,2026-12-02T11:30:00Z\n",
            "00999,,5,10.00,50.00,2026-12-03T12:00:00Z\n",
            "01000,NULL,1,10.00,10.00,2026-12-01T10:00:00Z\n",
            "01001,SYN_CUST_BETA,2,10.00,20.00,\n"
        ),
    )
    .unwrap();
    let before_digest = sha256_file_prefixed(&orig).unwrap();

    let built = build_sanitized_copy(&SanitizeCopyRequest {
        original_path: orig.clone(),
        output_path: out.clone(),
        contract: contract(),
        target: target(),
        template_deps: None,
        selected_columns: vec!["customer_name".into(), "updated_at".into()],
        csv_options: CsvReadOptions::default(),
    })
    .unwrap();

    // 原样本字节不变
    assert_eq!(sha256_file_prefixed(&orig).unwrap(), before_digest);
    assert!(built.report.reread_verified);
    assert!(built.report.metadata_stripped);
    assert!(!built.report.mapping_exported);

    // 报告序列化后绝对不包含任何原客户名
    let report_json = serde_json::to_string(&built.report).unwrap();
    assert!(!report_json.contains("SYN_CUST_ALPHA"));
    assert!(!report_json.contains("SYN_CUST_BETA"));

    // 重读副本核对一致映射与空值/格式保留
    let mut reader = CsvStreamReader::open_path(&out, CsvReadOptions::default()).unwrap();
    let mut rows = Vec::new();
    while let Some(r) = reader.next_row().unwrap() {
        rows.push(r);
    }
    assert_eq!(rows.len(), 5);
    let c0 = rows[0].cells[1].display_text().unwrap();
    let c1 = rows[1].cells[1].display_text().unwrap();
    let c2 = rows[2].cells[1].display_text();
    let c3 = rows[3].cells[1].display_text().unwrap();
    let c4 = rows[4].cells[1].display_text().unwrap();
    // 同一客户两次出现映射一致，不同客户映射不同，空值与 NULL 保留
    assert_eq!(c0, c1);
    assert_ne!(c0, c4);
    assert_ne!(c0, "SYN_CUST_ALPHA");
    assert!(c2.is_none() || c2.as_deref() == Some(""));
    assert_eq!(c3, "NULL");
    // 日期时间保留 ISO 格式且同值同映射
    let t0 = rows[0].cells[5].display_text().unwrap();
    let t3 = rows[3].cells[5].display_text().unwrap();
    assert_eq!(t0, t3);
    assert!(t0.ends_with('Z') && t0.contains('T') && t0 != "2026-12-01T10:00:00Z");

    // 交付目录仅含副本，无映射表文件，审计通过
    let entries: Vec<String> = fs::read_dir(&bundle)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(entries, vec!["sanitized.csv"]);
    built.audit_delivery_dir(&bundle).unwrap();

    // 反例 1：映射表意外随包输出 → 阻止发布
    let leaked_map = bundle.join("replace-map.json");
    fs::write(&leaked_map, "{}").unwrap();
    let err = built.audit_delivery_dir(&bundle).unwrap_err();
    assert!(matches!(err, SanitizeCopyError::PublishBlocked(_)));
    assert!(err.to_string().contains("映射表"));
    fs::remove_file(&leaked_map).unwrap();

    // 反例 2：选定原文意外随包输出 → 阻止发布
    let leaked_txt = bundle.join("extra_note.txt");
    fs::write(&leaked_txt, "note mentions SYN_CUST_ALPHA").unwrap();
    let err = audit_delivery_bundle(&bundle, built.replaced_originals()).unwrap_err();
    assert!(matches!(err, SanitizeCopyError::PublishBlocked(_)));
    assert!(err.to_string().contains("选定原文残留"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn xlsx_pure_data_rebuild_strips_workbook_metadata_and_verifies_roundtrip() {
    let dir = temp_dir("xlsx");
    let orig = dir.join("sample.xlsx");
    let out = dir.join("sanitized.xlsx");

    // 写入带作者/标题/公司等敏感元信息的 XLSX 原件
    let mut wb = Workbook::new();
    let props = DocProperties::new()
        .set_author("SYN_SECRET_AUTHOR")
        .set_company("SYN_SECRET_CORP")
        .set_title("SYN_SECRET_TITLE");
    wb.set_properties(&props);
    let sheet = wb.add_worksheet();
    sheet.set_name("Orders").unwrap();
    for (c, h) in [
        "sku",
        "customer_name",
        "qty",
        "unit_price",
        "amount",
        "updated_at",
    ]
    .iter()
    .enumerate()
    {
        sheet.write_string(0, c as u16, *h).unwrap();
    }
    sheet.write_string(1, 0, "123").unwrap();
    sheet.write_string(1, 1, "SYN_CUST_XLSX").unwrap();
    sheet.write_number(1, 2, 10.0).unwrap();
    sheet.write_number(1, 3, 10.0).unwrap();
    sheet.write_number(1, 4, 100.0).unwrap();
    sheet.write_string(1, 5, "2026-12-01").unwrap();
    sheet.write_string(2, 0, "00123").unwrap();
    sheet.write_string(2, 1, "SYN_CUST_XLSX").unwrap();
    sheet.write_number(2, 2, 25.0).unwrap();
    sheet.write_number(2, 3, 10.0).unwrap();
    sheet.write_number(2, 4, 250.0).unwrap();
    wb.save(&orig).unwrap();

    let built = build_sanitized_copy(&SanitizeCopyRequest {
        original_path: orig.clone(),
        output_path: out.clone(),
        contract: contract(),
        target: target(),
        template_deps: None,
        selected_columns: vec!["customer_name".into()],
        csv_options: CsvReadOptions::default(),
    })
    .unwrap();
    assert!(built.report.reread_verified);
    assert!(built.report.metadata_stripped);

    // 核对重读结果同客户一致映射且未选中列不变
    let parsed = read_xlsx_rows(&out, None).unwrap();
    assert_eq!(parsed.rows.len(), 2);
    assert_eq!(
        parsed.rows[0].cells[1].display_text(),
        parsed.rows[1].cells[1].display_text()
    );
    assert_ne!(
        parsed.rows[0].cells[1].display_text().as_deref(),
        Some("SYN_CUST_XLSX")
    );
    assert_eq!(
        parsed.rows[1].cells[0].display_text().as_deref(),
        Some("00123")
    );

    // 检查 ZIP 内部所有 XML 文件，确保原工作簿作者/公司/标题元信息及原文已彻底剥离
    let file = fs::File::open(&out).unwrap();
    let mut archive = zip::ZipArchive::new(file).unwrap();
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).unwrap();
        let mut content = String::new();
        let _ = entry.read_to_string(&mut content);
        assert!(!content.contains("SYN_SECRET_AUTHOR"));
        assert!(!content.contains("SYN_SECRET_CORP"));
        assert!(!content.contains("SYN_SECRET_TITLE"));
        assert!(!content.contains("SYN_CUST_XLSX"));
    }

    let _ = fs::remove_dir_all(&dir);
}
