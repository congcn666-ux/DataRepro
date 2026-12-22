use std::fs;
use std::process::{Command, Stdio};

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_datarepro")
}

#[test]
fn subprocess_project_init_and_open_return_single_json_envelope_with_empty_stderr() {
    let dir = std::env::temp_dir().join(format!("datarepro_d1_04_proj_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);

    let init = Command::new(bin())
        .stdin(Stdio::null())
        .args([
            "project",
            "init",
            "--dir",
            dir.to_str().unwrap(),
            "--name",
            "命令行新建项目",
            "--mode",
            "dual",
            "--json",
        ])
        .output()
        .expect("run project init");

    assert_eq!(init.status.code(), Some(0));
    assert!(init.stderr.is_empty());
    let init_stdout = String::from_utf8(init.stdout).unwrap();
    assert_eq!(init_stdout.lines().count(), 1);
    let init_json: serde_json::Value = serde_json::from_str(init_stdout.trim()).unwrap();
    assert_eq!(init_json["ok"], true);
    assert_eq!(init_json["command"], "project.init");
    let project_id = init_json["data"]["project_id"]
        .as_str()
        .unwrap()
        .to_string();

    let open = Command::new(bin())
        .stdin(Stdio::null())
        .args(["project", "open", "--dir", dir.to_str().unwrap(), "--json"])
        .output()
        .expect("run project open");

    assert_eq!(open.status.code(), Some(0));
    assert!(open.stderr.is_empty());
    let open_stdout = String::from_utf8(open.stdout).unwrap();
    assert_eq!(open_stdout.lines().count(), 1);
    let open_json: serde_json::Value = serde_json::from_str(open_stdout.trim()).unwrap();
    assert_eq!(open_json["data"]["project_id"], project_id);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn subprocess_conflicting_and_unknown_flags_return_exit_code_2_with_stderr_diagnostics() {
    // 互斥参数 --json 与 --events
    let conflict = Command::new(bin())
        .stdin(Stdio::null())
        .args(["version", "--json", "--events"])
        .output()
        .expect("run conflicting flags");
    assert_eq!(conflict.status.code(), Some(2));
    assert!(conflict.stdout.is_empty());
    let conflict_err = String::from_utf8_lossy(&conflict.stderr);
    assert!(conflict_err.contains("参数不适用"));

    // 未知参数
    let unknown = Command::new(bin())
        .stdin(Stdio::null())
        .args(["version", "--bogus-flag"])
        .output()
        .expect("run unknown flag");
    assert_eq!(unknown.status.code(), Some(2));
    assert!(unknown.stdout.is_empty());
    assert!(!unknown.stderr.is_empty());
}

#[test]
fn subprocess_unenabled_commands_fail_explicitly_without_waiting_for_stdin() {
    let out = Command::new(bin())
        .stdin(Stdio::null())
        .args(["verify", "--json"])
        .output()
        .expect("run unenabled verify");

    assert_eq!(out.status.code(), Some(2));
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert_eq!(stdout.lines().count(), 1);
    let parsed: serde_json::Value = serde_json::from_str(stdout.trim()).unwrap();
    assert_eq!(parsed["ok"], false);
    assert_eq!(parsed["exit_code"], 2);
    assert_eq!(parsed["command"], "verify");
    assert!(parsed["summary"]
        .as_str()
        .unwrap()
        .contains("尚未在当前版本开放"));

    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("诊断:"));
}

#[test]
fn subprocess_events_mode_emits_terminal_jsonl_event() {
    let out = Command::new(bin())
        .stdin(Stdio::null())
        .args(["version", "--events"])
        .output()
        .expect("run events mode");

    assert_eq!(out.status.code(), Some(0));
    assert!(out.stderr.is_empty());
    let stdout = String::from_utf8(out.stdout).unwrap();
    let lines: Vec<&str> = stdout.lines().collect();
    assert!(!lines.is_empty());
    let last: serde_json::Value = serde_json::from_str(lines.last().unwrap()).unwrap();
    assert_eq!(last["event"], "terminal");
    assert_eq!(last["payload"]["ok"], true);
}
