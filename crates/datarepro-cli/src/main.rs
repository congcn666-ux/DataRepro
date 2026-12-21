//! DataRepro 命令行入口（不依赖桌面 WebView）。

use std::env;
use std::io::{self, Write};
use std::process;

use datarepro_app::engine_info;
use datarepro_core::ExitCode;

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let code = run(&args, &mut io::stdout(), &mut io::stderr());
    process::exit(code.as_i32());
}

fn run(args: &[String], stdout: &mut impl Write, stderr: &mut impl Write) -> ExitCode {
    let json_mode = args.iter().any(|arg| arg == "--json");
    let positional: Vec<&str> = args
        .iter()
        .map(String::as_str)
        .filter(|arg| !arg.starts_with('-'))
        .collect();

    if args.iter().any(|arg| arg == "-h" || arg == "--help") || positional.first() == Some(&"help")
    {
        let _ = writeln!(
            stdout,
            "DataRepro CLI\n用法: datarepro <version|help> [--json]\n说明: 纯命令行入口，不依赖桌面环境。"
        );
        return ExitCode::Ok;
    }

    if args.is_empty()
        || args.iter().any(|arg| arg == "-V" || arg == "--version")
        || positional.as_slice() == ["version"]
    {
        let outcome = engine_info();
        if json_mode {
            match serde_json::to_string(&outcome) {
                Ok(line) => {
                    let _ = writeln!(stdout, "{line}");
                    return outcome.exit_code;
                }
                Err(err) => {
                    let _ = writeln!(stderr, "错误: 序列化输出失败: {err}");
                    return ExitCode::ExecutionError;
                }
            }
        }
        let _ = writeln!(stdout, "{}", outcome.summary);
        return outcome.exit_code;
    }

    let _ = writeln!(
        stderr,
        "参数不适用: 未知命令或参数 {:?}。请使用 `datarepro --help` 查看可用命令。",
        args
    );
    ExitCode::InvalidInput
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_version_json_outputs_single_valid_json_object() {
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run(
            &["version".to_string(), "--json".to_string()],
            &mut out,
            &mut err,
        );
        assert_eq!(code, ExitCode::Ok);
        assert!(err.is_empty());
        let text = String::from_utf8(out).expect("utf-8 stdout");
        let parsed: serde_json::Value = serde_json::from_str(text.trim()).expect("valid json");
        assert_eq!(parsed["payload"]["name"], "datarepro");
        assert_eq!(parsed["payload"]["protocols"]["project"], 1);
    }

    #[test]
    fn cli_unknown_command_returns_invalid_input_exit_code() {
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run(&["nonexistent".to_string()], &mut out, &mut err);
        assert_eq!(code, ExitCode::InvalidInput);
        assert!(out.is_empty());
        let err_text = String::from_utf8(err).expect("utf-8 stderr");
        assert!(err_text.contains("参数不适用"));
    }
}
