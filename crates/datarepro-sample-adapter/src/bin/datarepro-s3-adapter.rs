//! S3 失败注入适配器。模式写在可执行文件旁的 `s3.mode`：
//! timeout、truncate、drift 或 uncommitted。漂移与未提交会真实导入 S1 商品表。
use datarepro_core::contract::{parse_and_validate_request, CommitStatus};
use datarepro_sample_adapter::{execute, Variant};
use std::{env, fs, path::PathBuf, process, thread, time::Duration};

fn main() {
    if let Err(err) = run() {
        eprintln!("s3-adapter 错误: {err}");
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
    let dir = exe.parent().ok_or("无法定位 S3 适配器目录")?;
    let mode = fs::read_to_string(dir.join("s3.mode"))
        .map_err(|e| format!("读取 s3.mode 失败: {e}"))?
        .trim()
        .to_string();
    let build_id = fs::read_to_string(dir.join("s3.build"))
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "datarepro-s3-adapter@0.1.0".into());

    let work_dir = PathBuf::from(&req.work_dir);
    let output_dir = PathBuf::from(&req.output_dir);
    fs::create_dir_all(&work_dir).map_err(|e| e.to_string())?;
    fs::create_dir_all(&output_dir).map_err(|e| e.to_string())?;

    match mode.as_str() {
        "timeout" => {
            let cancel = work_dir.join("cancel.request");
            loop {
                if cancel.is_file() {
                    return Ok(());
                }
                thread::sleep(Duration::from_millis(20));
            }
        }
        "truncate" => {
            fs::write(output_dir.join("records.jsonl"), b"{\"sku\":\"trunc")
                .map_err(|e| e.to_string())?;
            Ok(())
        }
        "drift" => {
            let count = bump_count(dir)?;
            let variant = if count <= 1 { Variant::B } else { Variant::A };
            execute(Some(variant), Some(&build_id), CommitStatus::Committed)
        }
        "uncommitted" => execute(
            Some(Variant::B),
            Some(&build_id),
            CommitStatus::NotCommitted,
        ),
        "text_trigger" => {
            let raw = fs::read_to_string(&req.input_path).unwrap_or_default();
            let variant = if raw.contains("SYN_VIP_TRIGGER") {
                Variant::B
            } else {
                Variant::A
            };
            execute(Some(variant), Some(&build_id), CommitStatus::Committed)
        }
        other => Err(format!("不支持的 S3 模式 `{other}`")),
    }
}

fn bump_count(dir: &std::path::Path) -> Result<u32, String> {
    let count_path = dir.join("s3.count");
    let current = fs::read_to_string(&count_path)
        .ok()
        .and_then(|value| value.trim().parse::<u32>().ok())
        .unwrap_or(0)
        + 1;
    fs::write(&count_path, current.to_string()).map_err(|e| e.to_string())?;
    Ok(current)
}
