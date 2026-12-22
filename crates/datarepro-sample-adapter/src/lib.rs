//! 受控商品导入样例适配器（遵循 v1 接入契约）。
//!
//! 固定入口仅需 `--request <request.json>`，兼容探测入口用法：`datarepro-sample-adapter --variant <a|b> --request <request.json>`
//! - `a`：正确保留文本货号（如 `"00123"` 与 `"123"` 严格区分）
//! - `b`：已知缺陷行为——将纯数字货号按整数解析（去前导零）导致后行覆盖前行
//!
//! 每次运行在独立的 `work_dir` 中复制种子、模拟事务提交、导出 `records.jsonl`，
//! 并在记录文件完全落盘关闭后最后发布 `manifest.json`。

use std::collections::BTreeMap;
use std::env;
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process;

use datarepro_core::contract::{
    parse_and_validate_request, CommitStatus, CompletionManifest, FieldSchema, FieldType,
    InvocationStatus, NegotiatedVersion, ProtocolVersion, RecordLine, SnapshotSourceKind,
    SourceRef, TypedValue,
};
use datarepro_infra::hash::sha256_file_prefixed;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Variant {
    /// 正确保留文本键的基准版 A。
    A,
    /// 将纯数字货号误转整数导致覆盖的缺陷版 B。
    B,
}

impl Variant {
    fn build_id(self) -> &'static str {
        match self {
            Self::A => concat!("datarepro-sample-adapter-a@", env!("CARGO_PKG_VERSION")),
            Self::B => concat!("datarepro-sample-adapter-b@", env!("CARGO_PKG_VERSION")),
        }
    }
}

#[derive(Debug, Clone)]
struct StoredItem {
    sku: String,
    product_name: String,
    qty: i64,
    unit_price: String,
    amount: String,
    updated_at: String,
    source_refs: Vec<SourceRef>,
}

pub fn launch(fixed: Option<Variant>) {
    if let Err(err) = run(fixed) {
        eprintln!("sample-adapter 错误: {err}");
        process::exit(1);
    }
}

fn run(fixed: Option<Variant>) -> Result<(), String> {
    let args: Vec<String> = env::args().skip(1).collect();
    let mut variant = fixed;
    let mut request_path: Option<PathBuf> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--variant" if variant.is_none() => {
                i += 1;
                let v = args.get(i).ok_or("--variant 缺少参数（a 或 b）")?;
                variant = match v.as_str() {
                    "a" | "A" => Some(Variant::A),
                    "b" | "B" => Some(Variant::B),
                    other => return Err(format!("不支持的 variant `{other}`，仅支持 a 或 b")),
                };
            }
            "--request" if request_path.is_none() => {
                i += 1;
                let p = args.get(i).ok_or("--request 缺少文件路径")?;
                request_path = Some(PathBuf::from(p));
            }
            other => return Err(format!("未知参数: {other}")),
        }
        i += 1;
    }

    let variant = variant.ok_or("缺少必填参数 --variant <a|b>")?;
    let request_path = request_path.ok_or("缺少必填参数 --request <path>")?;

    let req_raw = fs::read_to_string(&request_path)
        .map_err(|e| format!("读取请求清单失败 {}: {e}", request_path.display()))?;
    let req = parse_and_validate_request(&req_raw).map_err(|e| format!("请求清单校验失败: {e}"))?;

    let work_dir = PathBuf::from(&req.work_dir);
    let output_dir = PathBuf::from(&req.output_dir);
    let seed_src = PathBuf::from(&req.seed_ref);
    let input_path = PathBuf::from(&req.input_path);

    fs::create_dir_all(&work_dir)
        .map_err(|e| format!("创建 work_dir 失败 {}: {e}", work_dir.display()))?;
    fs::create_dir_all(&output_dir)
        .map_err(|e| format!("创建 output_dir 失败 {}: {e}", output_dir.display()))?;

    // 1. 隔离复制种子到本次 work_dir，禁止修改原始种子文件
    let seed_copy = work_dir.join("seed_copy.dat");
    fs::copy(&seed_src, &seed_copy).map_err(|e| {
        format!(
            "复制种子失败 {} -> {}: {e}",
            seed_src.display(),
            seed_copy.display()
        )
    })?;

    // 2. 在本次独立 work_dir 内执行导入并持久化已提交状态
    let committed_rows = import_csv(&input_path, variant)?;
    let committed_store_path = work_dir.join("committed_state.json");
    let state_payload = serde_json::json!({
        "invocation_id": req.invocation_id,
        "build_id": variant.build_id(),
        "seed_digest": sha256_file_prefixed(&seed_copy)?,
        "committed_row_count": committed_rows.len(),
    });
    fs::write(
        &committed_store_path,
        serde_json::to_vec_pretty(&state_payload).map_err(|e| e.to_string())?,
    )
    .map_err(|e| format!("写入本地提交状态失败: {e}"))?;

    // 3. 从已提交状态写出 records.jsonl 并关闭文件
    let records_path = output_dir.join("records.jsonl");
    {
        let file = File::create(&records_path)
            .map_err(|e| format!("创建 records.jsonl 失败 {}: {e}", records_path.display()))?;
        let mut writer = BufWriter::new(file);
        for (idx, item) in committed_rows.iter().enumerate() {
            let mut fields = BTreeMap::new();
            fields.insert("sku".to_string(), TypedValue::Text(item.sku.clone()));
            fields.insert(
                "product_name".to_string(),
                TypedValue::Text(item.product_name.clone()),
            );
            fields.insert("qty".to_string(), TypedValue::Integer(item.qty));
            fields.insert(
                "unit_price".to_string(),
                TypedValue::Decimal(item.unit_price.clone()),
            );
            fields.insert(
                "amount".to_string(),
                TypedValue::Decimal(item.amount.clone()),
            );
            fields.insert(
                "updated_at".to_string(),
                TypedValue::DateTime(item.updated_at.clone()),
            );

            let line = RecordLine {
                ordinal: (idx + 1) as u64,
                fields,
                source_refs: item.source_refs.clone(),
            };
            let encoded = serde_json::to_string(&line).map_err(|e| e.to_string())?;
            writeln!(writer, "{encoded}").map_err(|e| format!("写入 records.jsonl 失败: {e}"))?;
        }
        writer
            .flush()
            .map_err(|e| format!("刷新 records.jsonl 失败: {e}"))?;
    }

    // 4. 在 records.jsonl 完全关闭后计算摘要并最后发布 manifest.json
    let records_digest = sha256_file_prefixed(&records_path)?;
    let manifest = CompletionManifest {
        protocol: NegotiatedVersion(ProtocolVersion::v1()),
        source_kind: SnapshotSourceKind::CommittedImport,
        invocation_id: Some(req.invocation_id),
        build_id: Some(variant.build_id().to_string()),
        status: InvocationStatus::Succeeded,
        commit_status: CommitStatus::Committed,
        row_count: committed_rows.len() as u64,
        fields: vec![
            FieldSchema {
                name: "sku".to_string(),
                field_type: FieldType::Text,
                nullable: false,
            },
            FieldSchema {
                name: "product_name".to_string(),
                field_type: FieldType::Text,
                nullable: false,
            },
            FieldSchema {
                name: "qty".to_string(),
                field_type: FieldType::Integer,
                nullable: false,
            },
            FieldSchema {
                name: "unit_price".to_string(),
                field_type: FieldType::Decimal,
                nullable: false,
            },
            FieldSchema {
                name: "amount".to_string(),
                field_type: FieldType::Decimal,
                nullable: false,
            },
            FieldSchema {
                name: "updated_at".to_string(),
                field_type: FieldType::DateTime,
                nullable: false,
            },
        ],
        records_digest,
        records_file: "records.jsonl".to_string(),
        diagnostics: None,
    };

    let manifest_tmp = output_dir.join("manifest.json.tmp");
    let manifest_final = output_dir.join("manifest.json");
    let manifest_bytes = serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?;
    fs::write(&manifest_tmp, &manifest_bytes).map_err(|e| format!("写入临时清单失败: {e}"))?;
    fs::rename(&manifest_tmp, &manifest_final)
        .map_err(|e| format!("原子发布 manifest.json 失败: {e}"))?;

    Ok(())
}

fn import_csv(input_path: &Path, variant: Variant) -> Result<Vec<StoredItem>, String> {
    let raw = fs::read_to_string(input_path)
        .map_err(|e| format!("读取输入 CSV 失败 {}: {e}", input_path.display()))?;
    let mut lines = raw.lines();
    let header = lines.next().ok_or("输入 CSV 为空，缺少表头")?;
    let cols: Vec<&str> = header.trim_start_matches('\u{feff}').split(',').collect();
    if cols.len() < 6 {
        return Err(format!(
            "输入 CSV 列数不足，期望至少 6 列，实际 {}",
            cols.len()
        ));
    }

    let mut stored: Vec<StoredItem> = Vec::new();
    for (idx, line) in lines.enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let parts: Vec<&str> = line.split(',').collect();
        if parts.len() != 6 {
            return Err(format!(
                "第 {} 数据行列数不匹配：期望 6，实际 {}",
                idx + 1,
                parts.len()
            ));
        }

        let logical_row = (idx + 1) as u64;
        let physical_row = logical_row + 1;
        let raw_sku = parts[0].to_string();
        let sku = match variant {
            Variant::A => raw_sku,
            Variant::B => {
                if !raw_sku.is_empty() && raw_sku.bytes().all(|b| b.is_ascii_digit()) {
                    let trimmed = raw_sku.trim_start_matches('0');
                    if trimmed.is_empty() {
                        "0".to_string()
                    } else {
                        trimmed.to_string()
                    }
                } else {
                    raw_sku
                }
            }
        };

        let qty: i64 = parts[2]
            .parse()
            .map_err(|e| format!("第 {logical_row} 行 qty 解析失败: {e}"))?;

        let source_ref = SourceRef {
            sheet: None,
            logical_row,
            physical_start_row: physical_row,
            physical_end_row: physical_row,
            origin_row: Some(logical_row),
        };

        let new_item = StoredItem {
            sku,
            product_name: parts[1].to_string(),
            qty,
            unit_price: parts[3].to_string(),
            amount: parts[4].to_string(),
            updated_at: parts[5].to_string(),
            source_refs: vec![source_ref],
        };

        if let Some(existing) = stored.iter_mut().find(|r| r.sku == new_item.sku) {
            let mut merged_refs = existing.source_refs.clone();
            merged_refs.extend(new_item.source_refs);
            *existing = StoredItem {
                source_refs: merged_refs,
                ..new_item
            };
        } else {
            stored.push(new_item);
        }
    }

    Ok(stored)
}
