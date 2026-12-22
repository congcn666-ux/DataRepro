//! S3 失败注入适配器。模式写在可执行文件旁的 `s3.mode`：timeout 或 truncate。
use datarepro_core::contract::parse_and_validate_request;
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
    let mode_path = exe.with_file_name("s3.mode");
    let mode = fs::read_to_string(&mode_path)
        .map_err(|e| format!("读取 {} 失败: {e}", mode_path.display()))?
        .trim()
        .to_string();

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
        other => Err(format!("不支持的 S3 模式 `{other}`")),
    }
}
