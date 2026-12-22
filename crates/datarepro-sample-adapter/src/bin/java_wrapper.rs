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
    let args: Vec<_> = env::args_os().skip(1).collect();
    if args.len() != 2 || args[0] != "--request" || args[1].is_empty() {
        process::exit(2);
    }
    // 先按调用方工作目录解析路径。Windows 环境块保留 Unicode，
    // 避免 JDK 启动器按本机代码页转换中文命令行参数。
    let request = std::path::absolute(&args[1]).unwrap_or_else(|_| process::exit(2));
    let status = Command::new(java.trim())
        .current_dir(dir)
        .env("DATAREPRO_JAVA_REQUEST", request)
        .args(["-jar", "product_adapter.jar", "--request-env"])
        .status()
        .unwrap_or_else(|_| process::exit(2));
    process::exit(status.code().unwrap_or(1));
}
