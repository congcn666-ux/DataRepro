use std::fs;
use std::process::Command;

#[test]
fn smoke_cli_runs_in_directory_with_spaces_without_desktop() {
    let bin = env!("CARGO_BIN_EXE_datarepro");
    let unique = format!("datarepro smoke dir with spaces {}", std::process::id());
    let spaced_dir = std::env::temp_dir().join(unique);
    fs::create_dir_all(&spaced_dir).expect("create temp dir with spaces");

    let output = Command::new(bin)
        .current_dir(&spaced_dir)
        .args(["version", "--json"])
        .output()
        .expect("spawn datarepro cli");

    let _ = fs::remove_dir_all(&spaced_dir);

    assert!(
        output.status.success(),
        "CLI exited with {:?}, stderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.stderr.is_empty(),
        "expected empty stderr in json mode, got: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout = String::from_utf8(output.stdout).expect("utf-8 stdout");
    assert_eq!(stdout.lines().count(), 1);
    let value: serde_json::Value =
        serde_json::from_str(stdout.trim()).expect("stdout must be valid JSON");
    assert_eq!(value["ok"], true);
    assert_eq!(value["exit_code"], 0);
    assert_eq!(value["data"]["name"], "datarepro");
    assert_eq!(value["data"]["protocols"]["project"], 1);
    assert_eq!(value["data"]["protocols"]["adapter"], 1);
    assert_eq!(value["data"]["protocols"]["case"], 1);
}
