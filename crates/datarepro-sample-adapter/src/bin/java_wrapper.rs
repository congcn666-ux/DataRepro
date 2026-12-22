//! 启动已登记的 Java 包装器。解释器与 jar 路径来自同目录旁路文件。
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
    let java = fs::read_to_string(dir.join("java.path")).unwrap_or_else(|_| process::exit(2));
    let jar = dir.join("product_adapter.jar");
    let status = Command::new(java.trim())
        .arg("-jar")
        .arg(jar)
        .args(env::args_os().skip(1))
        .status()
        .unwrap_or_else(|_| process::exit(2));
    process::exit(status.code().unwrap_or(1));
}
