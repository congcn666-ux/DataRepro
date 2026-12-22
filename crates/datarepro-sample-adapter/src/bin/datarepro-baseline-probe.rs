//! D4-05 基线探针。模式写在可执行文件旁：always、format 或 drift。
use datarepro_core::contract::{
    parse_and_validate_request, CommitStatus, CompletionManifest, FieldSchema, FieldType,
    InvocationStatus, NegotiatedVersion, ProtocolVersion, RecordLine, SnapshotSourceKind,
    TypedValue,
};
use datarepro_infra::hash::sha256_file_prefixed;
use std::{
    collections::BTreeMap,
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    process,
};

fn main() {
    if let Err(err) = run() {
        eprintln!("baseline-probe 错误: {err}");
        process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let mut request_path: Option<PathBuf> = None;
    let args: Vec<String> = env::args().skip(1).collect();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--request" if request_path.is_none() => {
                i += 1;
                let p = args.get(i).ok_or("--request 缺少文件路径")?;
                request_path = Some(PathBuf::from(p));
            }
            other => return Err(format!("未知参数: {other}")),
        }
        i += 1;
    }
    let request_path = request_path.ok_or("缺少必填参数 --request <path>")?;
    let req_raw = fs::read_to_string(&request_path)
        .map_err(|e| format!("读取请求清单失败 {}: {e}", request_path.display()))?;
    let req = parse_and_validate_request(&req_raw).map_err(|e| format!("请求清单校验失败: {e}"))?;

    let exe = env::current_exe().map_err(|e| e.to_string())?;
    let dir = exe.parent().ok_or("无法定位探针目录")?;
    let mode = fs::read_to_string(dir.join("probe.mode"))
        .map_err(|e| format!("读取 probe.mode 失败: {e}"))?
        .trim()
        .to_string();
    let side = fs::read_to_string(dir.join("probe.side"))
        .map_err(|e| format!("读取 probe.side 失败: {e}"))?
        .trim()
        .to_string();

    let work_dir = PathBuf::from(&req.work_dir);
    let output_dir = PathBuf::from(&req.output_dir);
    fs::create_dir_all(&work_dir).map_err(|e| e.to_string())?;
    fs::create_dir_all(&output_dir).map_err(|e| e.to_string())?;
    let seed_copy = work_dir.join("seed_copy.dat");
    fs::copy(&req.seed_ref, &seed_copy).map_err(|e| e.to_string())?;

    let trigger = should_trigger(dir, &mode, Path::new(&req.input_path))?;
    let rows = emit_rows(&side, trigger)?;
    let records_path = output_dir.join("records.jsonl");
    {
        let mut file = fs::File::create(&records_path).map_err(|e| e.to_string())?;
        for (index, fields) in rows.iter().enumerate() {
            let line = RecordLine {
                ordinal: (index as u64) + 1,
                fields: fields.clone(),
                source_refs: vec![],
            };
            serde_json::to_writer(&mut file, &line).map_err(|e| e.to_string())?;
            writeln!(file).map_err(|e| e.to_string())?;
        }
        file.sync_all().map_err(|e| e.to_string())?;
    }
    let records_digest = sha256_file_prefixed(&records_path)?;
    let manifest = CompletionManifest {
        protocol: NegotiatedVersion(ProtocolVersion::v1()),
        source_kind: SnapshotSourceKind::CommittedImport,
        invocation_id: Some(req.invocation_id),
        build_id: Some(format!("datarepro-baseline-probe-{side}@0.1.0")),
        status: InvocationStatus::Succeeded,
        commit_status: CommitStatus::Committed,
        row_count: rows.len() as u64,
        fields: vec![
            FieldSchema {
                name: "sku".into(),
                field_type: FieldType::Text,
                nullable: false,
            },
            FieldSchema {
                name: "amount".into(),
                field_type: FieldType::Decimal,
                nullable: false,
            },
        ],
        records_digest,
        records_file: "records.jsonl".into(),
        diagnostics: None,
    };
    let tmp = output_dir.join("manifest.json.tmp");
    fs::write(
        &tmp,
        serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    fs::rename(&tmp, output_dir.join("manifest.json")).map_err(|e| e.to_string())?;
    Ok(())
}

fn should_trigger(dir: &Path, mode: &str, input: &Path) -> Result<bool, String> {
    match mode {
        "always" => Ok(true),
        "format" => {
            let expected = fs::read_to_string(dir.join("probe.digest"))
                .map_err(|e| format!("读取 probe.digest 失败: {e}"))?;
            Ok(sha256_file_prefixed(input)? == expected.trim())
        }
        "drift" => {
            let count_path = dir.join("probe.count");
            let current = fs::read_to_string(&count_path)
                .ok()
                .and_then(|s| s.trim().parse::<u32>().ok())
                .unwrap_or(0)
                + 1;
            fs::write(&count_path, current.to_string()).map_err(|e| e.to_string())?;
            Ok(current <= 1)
        }
        other => Err(format!("不支持的探针模式 `{other}`")),
    }
}

fn emit_rows(side: &str, trigger: bool) -> Result<Vec<BTreeMap<String, TypedValue>>, String> {
    let row = |sku: &str, amount: &str| {
        BTreeMap::from([
            ("sku".into(), TypedValue::Text(sku.into())),
            ("amount".into(), TypedValue::Decimal(amount.into())),
        ])
    };
    match (side, trigger) {
        ("a", true) | ("a", false) | ("b", false) => {
            Ok(vec![row("00123", "10.00"), row("123", "125.00")])
        }
        ("b", true) => Ok(vec![row("123", "495.00")]),
        (other, _) => Err(format!("不支持的探针侧 `{other}`")),
    }
}
