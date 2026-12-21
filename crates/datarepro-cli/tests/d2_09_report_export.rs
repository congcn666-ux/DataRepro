//! D2-09 离线 HTML 与 JSON 报告导出 CLI 集成测试（覆盖 F15-T02）。

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use datarepro_core::contract::FieldType;
use datarepro_core::rules::{
    CompareContract, DecimalSpec, FieldRuleSpec, RoundingMode, TextNormalization,
};

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_datarepro")
}

fn temp_dir(tag: &str) -> PathBuf {
    static SEQ: AtomicU64 = AtomicU64::new(1);
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "datarepro_d2_09_{tag}_{}_{}",
        std::process::id(),
        n
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_contract(path: &Path) {
    let mut map = BTreeMap::new();
    for col in ["sku", "product_name", "amount"] {
        map.insert(col.to_string(), col.to_string());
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
        allowed_changes: vec![],
        assertions: vec![],
        protected_target_fields: vec![],
    };
    fs::write(path, serde_json::to_vec_pretty(&contract).unwrap()).unwrap();
}

/// F15-T02：
/// - 含尖括号与引号的单元格值在离线 HTML 报告中严格按文本转义展示，不含未转义 `<script>`，不含外部公网资源；
/// - 离线 HTML 与 JSON 共用同一摘要模型，计数与截断提示严格一致；
/// - 未显式确认开启原值时拒绝；已有同名报告时拒绝覆盖且原件字节未改动。
#[test]
fn f15_t02_offline_html_json_escape_truncation_and_no_overwrite() {
    let dir = temp_dir("f15_t02");
    let proj_dir = dir.join("proj");
    let out_dir = dir.join("reports");

    let init = Command::new(bin())
        .stdin(Stdio::null())
        .args([
            "project",
            "init",
            "--dir",
            proj_dir.to_str().unwrap(),
            "--name",
            "D2-09 报告导出测试",
            "--mode",
            "snapshot",
            "--json",
        ])
        .output()
        .unwrap();
    assert_eq!(init.status.code(), Some(0));

    // 构造 15 条差异，其中第一条包含典型尖括号、双引号、单引号与 & 字符
    let left_csv = dir.join("left.csv");
    let right_csv = dir.join("right.csv");
    let mut left_buf = String::from("sku,product_name,amount\n");
    let mut right_buf = String::from("sku,product_name,amount\n");
    left_buf.push_str("SKU-0001,\"<script>alert(\"\"xss\"\")</script>\",10.00\n");
    right_buf.push_str("SKU-0001,\"O'Reilly & \"\"Quotes\"\" <tag>\",10.00\n");
    for i in 2..=15 {
        left_buf.push_str(&format!("SKU-{i:04},Item-{i},10.00\n"));
        right_buf.push_str(&format!("SKU-{i:04},Item-{i},20.00\n"));
    }
    fs::write(&left_csv, left_buf).unwrap();
    fs::write(&right_csv, right_buf).unwrap();

    let contract_path = dir.join("contract.json");
    write_contract(&contract_path);

    let cmp = Command::new(bin())
        .stdin(Stdio::null())
        .args([
            "compare",
            "--project",
            proj_dir.to_str().unwrap(),
            "--left",
            left_csv.to_str().unwrap(),
            "--right",
            right_csv.to_str().unwrap(),
            "--contract",
            contract_path.to_str().unwrap(),
            "--json",
        ])
        .output()
        .unwrap();
    assert_eq!(cmp.status.code(), Some(1));
    let cmp_json: serde_json::Value = serde_json::from_slice(&cmp.stdout).unwrap();
    let run_id = cmp_json["data"]["manifest"]["run_id"]
        .as_str()
        .unwrap()
        .to_string();

    // 1. 仅传 --include-raw-values 但未传 --confirm-raw-values -> 返回退出码 2 拒绝
    let deny_raw = Command::new(bin())
        .stdin(Stdio::null())
        .args([
            "report",
            "--project",
            proj_dir.to_str().unwrap(),
            "--run-id",
            &run_id,
            "--out-dir",
            out_dir.to_str().unwrap(),
            "--include-raw-values",
            "--json",
        ])
        .output()
        .unwrap();
    assert_eq!(deny_raw.status.code(), Some(2));

    // 2. 默认遮盖导出（preview-limit=5，验证截断与零原值泄露）
    let masked_out = Command::new(bin())
        .stdin(Stdio::null())
        .args([
            "report",
            "--project",
            proj_dir.to_str().unwrap(),
            "--run-id",
            &run_id,
            "--out-dir",
            out_dir.to_str().unwrap(),
            "--name",
            "masked_sample",
            "--preview-limit",
            "5",
            "--json",
        ])
        .output()
        .unwrap();
    assert_eq!(masked_out.status.code(), Some(0));
    assert!(masked_out.stderr.is_empty());

    let masked_html = fs::read_to_string(out_dir.join("masked_sample.html")).unwrap();
    let masked_json_raw = fs::read_to_string(out_dir.join("masked_sample.json")).unwrap();
    let masked_json: serde_json::Value = serde_json::from_str(&masked_json_raw).unwrap();

    assert_eq!(masked_json["masking_applied"], true);
    assert_eq!(masked_json["truncation"]["total_diff_items"], 15);
    assert_eq!(masked_json["truncation"]["shown_diff_items"], 5);
    assert_eq!(masked_json["truncation"]["truncated"], true);
    assert!(!masked_html.contains("SKU-0001"));
    assert!(!masked_html.contains("O'Reilly"));
    assert!(!masked_html.contains("http://"));
    assert!(!masked_html.contains("https://"));
    assert!(masked_html.contains("已截断展示：当前显示 5 条，明细总计 15 条"));

    // 3. 显式确认包含原值导出，验证 HTML 精确转义尖括号与引号（F15-T02）且与 JSON 计数一致
    let raw_out = Command::new(bin())
        .stdin(Stdio::null())
        .args([
            "report",
            "--project",
            proj_dir.to_str().unwrap(),
            "--run-id",
            &run_id,
            "--out-dir",
            out_dir.to_str().unwrap(),
            "--name",
            "raw_escaped",
            "--preview-limit",
            "5",
            "--include-raw-values",
            "--confirm-raw-values",
            "--json",
        ])
        .output()
        .unwrap();
    assert_eq!(raw_out.status.code(), Some(0));

    let raw_html = fs::read_to_string(out_dir.join("raw_escaped.html")).unwrap();
    let raw_json_val: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(out_dir.join("raw_escaped.json")).unwrap())
            .unwrap();

    assert!(
        !raw_html.contains("<script>"),
        "HTML 报告不得包含未转义的 <script> 标签"
    );
    assert!(
        raw_html.contains("&lt;script&gt;alert(&quot;xss&quot;)&lt;/script&gt;"),
        "尖括号与双引号必须按文本转义展示"
    );
    assert!(
        raw_html.contains("O&#39;Reilly &amp; &quot;Quotes&quot; &lt;tag&gt;"),
        "单引号、&、双引号与尖括号必须按文本转义展示"
    );
    assert_eq!(raw_json_val["summary"]["modified_keys"], 15);
    assert!(raw_html.contains("<span class=\"k\">修改键数</span><span class=\"v\">15</span>"));

    // 4. 已有同名报告时拒绝覆盖，原件内容完好无损且目录内无 .tmp 残留
    let before_bytes = fs::read(out_dir.join("raw_escaped.html")).unwrap();
    let overwrite_attempt = Command::new(bin())
        .stdin(Stdio::null())
        .args([
            "report",
            "--project",
            proj_dir.to_str().unwrap(),
            "--run-id",
            &run_id,
            "--out-dir",
            out_dir.to_str().unwrap(),
            "--name",
            "raw_escaped",
            "--json",
        ])
        .output()
        .unwrap();
    assert_eq!(overwrite_attempt.status.code(), Some(2));
    let after_bytes = fs::read(out_dir.join("raw_escaped.html")).unwrap();
    assert_eq!(
        before_bytes, after_bytes,
        "已有同名报告文件不得被修改或覆盖"
    );

    for entry in fs::read_dir(&out_dir).unwrap() {
        let name = entry.unwrap().file_name().to_string_lossy().to_string();
        assert!(
            !name.ends_with(".tmp"),
            "失败导出后输出目录不得残留临时文件: {name}"
        );
    }

    let _ = fs::remove_dir_all(&dir);
}
