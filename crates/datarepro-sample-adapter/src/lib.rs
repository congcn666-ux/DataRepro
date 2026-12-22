//! 受控商品导入样例适配器（遵循 v1 接入契约）。
//!
//! 固定入口仅需 `--request <request.json>`，兼容探测入口用法：`datarepro-sample-adapter --variant <a|b|c|empty> --request <request.json>`
//! - `a`：正确保留文本货号（如 `"00123"` 与 `"123"` 严格区分）
//! - `b`：已知缺陷行为——将纯数字货号按整数解析（去前导零）导致后行覆盖前行
//! - `c`：修复版，行为与基准版 A 相同
//! - `empty`：故意不写任何记录，用于验证目标消失但正向预期失败
//!
//! 每次运行在独立的 `work_dir` 中复制种子、执行 SQLite 事务提交、导出 `records.jsonl`，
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
use datarepro_core::{contract::is_valid_decimal_string, tabular::CellRawValue};
use datarepro_infra::csv_reader::CsvStreamReader;
use datarepro_infra::hash::sha256_file_prefixed;
use rusqlite::{params, Connection, OpenFlags};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Variant {
    /// 正确保留文本键的基准版 A。
    A,
    /// 将纯数字货号误转整数导致覆盖的缺陷版 B。
    B,
    /// 修复版 C，正确保留文本货号。
    C,
    /// 故意不写任何记录的空导入。
    Empty,
    /// 精简样本正确，但原表另一商品数量被改错。
    NewError,
    /// 与错误基准同样把货号 123 的数量写成 99。
    WrongQty,
}

impl Variant {
    fn build_id(self) -> &'static str {
        match self {
            Self::A => concat!("datarepro-sample-adapter-a@", env!("CARGO_PKG_VERSION")),
            Self::B => concat!("datarepro-sample-adapter-b@", env!("CARGO_PKG_VERSION")),
            Self::C => concat!("datarepro-sample-adapter-c@", env!("CARGO_PKG_VERSION")),
            Self::Empty => concat!("datarepro-sample-adapter-empty@", env!("CARGO_PKG_VERSION")),
            Self::NewError => concat!(
                "datarepro-sample-adapter-new-error@",
                env!("CARGO_PKG_VERSION")
            ),
            Self::WrongQty => concat!(
                "datarepro-sample-adapter-wrong-qty@",
                env!("CARGO_PKG_VERSION")
            ),
        }
    }
}

pub fn launch(fixed: Option<Variant>) {
    if let Err(err) = execute(fixed, None, CommitStatus::Committed) {
        eprintln!("sample-adapter 错误: {err}");
        process::exit(1);
    }
}

/// 按指定变体执行一次导入。`build_id` 为空时使用样例默认构建标识。
pub fn execute(
    fixed: Option<Variant>,
    build_id: Option<&str>,
    commit_status: CommitStatus,
) -> Result<(), String> {
    run(fixed, build_id, commit_status)
}

fn run(
    fixed: Option<Variant>,
    build_id_override: Option<&str>,
    commit_status: CommitStatus,
) -> Result<(), String> {
    let args: Vec<String> = env::args().skip(1).collect();
    let mut variant = fixed;
    let mut request_path: Option<PathBuf> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--variant" if variant.is_none() => {
                i += 1;
                let v = args
                    .get(i)
                    .ok_or("--variant 缺少参数（a、b、c 或 empty）")?;
                variant = match v.as_str() {
                    "a" | "A" => Some(Variant::A),
                    "b" | "B" => Some(Variant::B),
                    "c" | "C" => Some(Variant::C),
                    "empty" | "EMPTY" => Some(Variant::Empty),
                    "new-error" | "NEW-ERROR" => Some(Variant::NewError),
                    "wrong-qty" | "WRONG-QTY" => Some(Variant::WrongQty),
                    other => {
                        return Err(format!(
                        "不支持的 variant `{other}`，仅支持 a、b、c、empty、new-error 或 wrong-qty"
                    ))
                    }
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

    let variant = variant.ok_or("缺少必填参数 --variant <a|b|c|empty>")?;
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
    std::io::copy(
        &mut File::open(&seed_src).map_err(|e| e.to_string())?,
        &mut File::create_new(&seed_copy).map_err(|e| e.to_string())?,
    )
    .map_err(|e| {
        format!(
            "复制种子失败 {} -> {}: {e}",
            seed_src.display(),
            seed_copy.display()
        )
    })?;

    // 2. 在本次独立 work_dir 内执行导入并持久化已提交状态
    let db_path = work_dir.join("products.sqlite");
    let committed_count = import_csv(&input_path, &db_path, variant).map_err(|e| e.to_string())?;
    let build_id = build_id_override.unwrap_or_else(|| variant.build_id());
    let committed_store_path = work_dir.join("committed_state.json");
    let state_payload = serde_json::json!({
        "invocation_id": req.invocation_id,
        "build_id": build_id,
        "seed_digest": sha256_file_prefixed(&seed_copy)?,
        "committed_row_count": committed_count,
        "commit_status": commit_status,
    });
    fs::write(
        &committed_store_path,
        serde_json::to_vec_pretty(&state_payload).map_err(|e| e.to_string())?,
    )
    .map_err(|e| format!("写入本地提交状态失败: {e}"))?;

    // 3. 从已提交状态写出 records.jsonl 并关闭文件
    let records_path = output_dir.join("records.jsonl");
    export_committed(&db_path, &records_path, committed_count).map_err(|e| e.to_string())?;

    // 4. 在 records.jsonl 完全关闭后计算摘要并最后发布 manifest.json
    let records_digest = sha256_file_prefixed(&records_path)?;
    let manifest = CompletionManifest {
        protocol: NegotiatedVersion(ProtocolVersion::v1()),
        source_kind: SnapshotSourceKind::CommittedImport,
        invocation_id: Some(req.invocation_id),
        build_id: Some(build_id.to_string()),
        status: InvocationStatus::Succeeded,
        commit_status,
        row_count: committed_count,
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

type SampleResult<T> = Result<T, Box<dyn std::error::Error>>;

fn import_csv(input: &Path, db_path: &Path, variant: Variant) -> SampleResult<u64> {
    let mut csv = CsvStreamReader::open_path(input, Default::default())?;
    if csv.header().columns
        != [
            "sku",
            "product_name",
            "qty",
            "unit_price",
            "amount",
            "updated_at",
        ]
    {
        return Err("商品表头与样例契约不符".into());
    }
    File::create_new(db_path)?;
    let mut db = Connection::open(db_path)?;
    db.execute_batch("CREATE TABLE products (
        first_row INTEGER PRIMARY KEY, sku TEXT NOT NULL UNIQUE, fields TEXT NOT NULL
    );
    CREATE TABLE sources (
        logical_row INTEGER PRIMARY KEY, sku TEXT NOT NULL, start_row INTEGER NOT NULL, end_row INTEGER NOT NULL
    );
    CREATE INDEX sources_by_sku ON sources(sku,logical_row);")?;
    let tx = db.transaction()?;
    {
        // 保留首次出现的顺序，键冲突时最后一行覆盖，所有输入行都保留来源。
        let mut upsert = tx.prepare(
            "INSERT INTO products VALUES (?1,?2,?3)
            ON CONFLICT(sku) DO UPDATE SET fields=excluded.fields",
        )?;
        let mut trace = tx.prepare("INSERT INTO sources VALUES (?1,?2,?3,?4)")?;
        while let Some(row) = csv.next_row()? {
            let i = row.logical_row;
            let text = |index: usize| match &row.cells[index] {
                CellRawValue::Text { value } => Ok(value.as_str()),
                _ => Err(format!("第 {i} 行存在非文本单元格")),
            };
            let raw = text(0)?;
            if variant == Variant::Empty {
                continue;
            }
            let sku = if variant == Variant::B
                && raw.bytes().all(|b| b.is_ascii_digit())
                && !raw.is_empty()
            {
                let digits = raw.trim_start_matches('0');
                if digits.is_empty() {
                    "0"
                } else {
                    digits
                }
            } else {
                raw
            };
            let mut qty = text(2)?
                .parse::<i64>()
                .map_err(|_| format!("第 {i} 行数量无效"))?;
            if variant == Variant::NewError && sku == "P00001" {
                qty += 1;
            }
            if variant == Variant::WrongQty && sku == "123" {
                qty = 99;
            }
            if !is_valid_decimal_string(text(3)?) || !is_valid_decimal_string(text(4)?) {
                return Err(format!("第 {i} 行单价或金额无效").into());
            }
            let fields = BTreeMap::from([
                ("sku", TypedValue::Text(sku.into())),
                ("product_name", TypedValue::Text(text(1)?.into())),
                ("qty", TypedValue::Integer(qty)),
                ("unit_price", TypedValue::Decimal(text(3)?.into())),
                ("amount", TypedValue::Decimal(text(4)?.into())),
                ("updated_at", TypedValue::DateTime(text(5)?.into())),
            ]);
            upsert.execute(params![i, sku, serde_json::to_string(&fields)?])?;
            trace.execute(params![
                i,
                sku,
                row.physical_start_row,
                row.physical_end_row
            ])?;
        }
    }
    tx.commit()?;
    Ok(db.query_row("SELECT COUNT(*) FROM products", [], |r| r.get(0))?)
}

/// 使用新只读连接导出已提交的行，不能访问导入事务的内存状态。
fn export_committed(db_path: &Path, records: &Path, count: u64) -> SampleResult<()> {
    let db = Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut items = db.prepare("SELECT sku,fields FROM products ORDER BY first_row")?;
    let mut sources = db.prepare(
        "SELECT logical_row,start_row,end_row FROM sources WHERE sku=?1 ORDER BY logical_row",
    )?;
    let mut rows = items.query([])?;
    let mut writer = BufWriter::new(File::create_new(records)?);
    let mut ordinal = 0;
    while let Some(row) = rows.next()? {
        let sku: String = row.get(0)?;
        let fields: String = row.get(1)?;
        let source_refs = sources
            .query_map([sku], |r| {
                let logical_row = r.get(0)?;
                Ok(SourceRef {
                    sheet: None,
                    logical_row,
                    physical_start_row: r.get(1)?,
                    physical_end_row: r.get(2)?,
                    origin_row: Some(logical_row),
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        ordinal += 1;
        let line = RecordLine {
            ordinal,
            fields: serde_json::from_str(&fields)?,
            source_refs,
        };
        serde_json::to_writer(&mut writer, &line)?;
        writeln!(writer)?;
    }
    if ordinal != count {
        return Err("已提交行数与导出行数不符".into());
    }
    writer.flush()?;
    writer.get_ref().sync_all()?;
    Ok(())
}
