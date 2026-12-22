//! 启动已登记的 Python 包装器。解释器与脚本路径来自同目录旁路文件。
use std::{
    env, fs,
    path::PathBuf,
    process::{self, Command},
};

fn main() {
    let dir = env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(PathBuf::from))
        .unwrap_or_else(|| process::exit(2));
    let python = fs::read_to_string(dir.join("python.path")).unwrap_or_else(|_| process::exit(2));
    let script = dir.join("product_adapter.py");
    let status = Command::new(python.trim())
        .arg(script)
        .args(env::args_os().skip(1))
        .status()
        .unwrap_or_else(|_| process::exit(2));
    process::exit(status.code().unwrap_or(1));
}
