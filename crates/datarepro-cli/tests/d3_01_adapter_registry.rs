use serde_json::{json, Value};
use std::{fs, process::Command, time::SystemTime};

#[test]
fn only_local_registration_can_resolve_a_project_reference() {
    let nonce = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("registry-{}-{nonce}", std::process::id()));
    let user = root.join("user");
    let foreign = root.join("foreign");
    fs::create_dir_all(&foreign).unwrap();
    fs::write(foreign.join("adapter.exe"), b"synthetic").unwrap();
    fs::write(foreign.join("dep.txt"), b"v1").unwrap();
    let canary = "SYNTHETIC_VALUE_DO_NOT_STORE";
    let run = |args: &[&str], expected: i32| -> Value {
        let output = Command::new(env!("CARGO_BIN_EXE_datarepro"))
            .current_dir(&foreign)
            .env("LOCALAPPDATA", &user)
            .env("XDG_DATA_HOME", &user)
            .env("TEST_SETTING", canary)
            .args(["adapter", "--json"])
            .args(args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(expected), "{output:?}");
        for data in [&output.stdout, &output.stderr] {
            let text = String::from_utf8_lossy(data);
            assert!(!text.contains(canary) && !text.contains("adapter.exe"));
        }
        let body: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(body["exit_code"], expected);
        body
    };
    let check = ["check", "--reference", "pin.json"];
    let pin = foreign.join("pin.json");
    fs::write(
        &pin,
        json!({"alias":"local","revision":1,"fingerprint":"fake"}).to_string(),
    )
    .unwrap();
    run(&check, 2);
    assert!(!user.exists(), "只读核对不能创建登记库");
    let register = |env: &str, code| {
        run(
            &[
                "register",
                "--alias",
                "local",
                "--executable",
                "adapter.exe",
                "--build-id",
                "v1",
                "--dependency",
                "dep.txt",
                "--format",
                "csv,xlsx",
                "--supports-reset",
                "--supports-trace",
                "--allow-env",
                env,
            ],
            code,
        )
    };
    register(&format!("TEST_SETTING={canary}"), 2);
    let result = register("TEST_SETTING", 0);
    let info = &result["data"];
    assert_eq!(info["reference"]["revision"], 1);
    assert_eq!(
        info["spec"],
        json!({"alias":"local","protocol":1,"build_id":"v1","formats":["csv","xlsx"],
        "allowed_env":["TEST_SETTING"],"supports_reset":true,"supports_trace":true})
    );
    let mut reference = info["reference"].clone();
    fs::write(&pin, reference.to_string()).unwrap();
    assert_eq!(run(&check, 0)["data"], *info);
    let mut forged = reference.clone();
    forged["fingerprint"] = json!("wrong");
    fs::write(&pin, forged.to_string()).unwrap();
    run(&check, 2);
    reference["executable"] = json!("adapter.exe");
    fs::write(&pin, reference.to_string()).unwrap();
    run(&check, 2);
    fs::write(&pin, info["reference"].to_string()).unwrap();
    fs::write(foreign.join("adapter.exe"), b"replaced").unwrap();
    run(&check, 2);
    let db = fs::read(user.join("DataRepro/trusted-adapters.sqlite")).unwrap();
    assert!(!db.windows(canary.len()).any(|w| w == canary.as_bytes()));
    assert!(!foreign.join("trusted-adapters.sqlite").exists());
    fs::remove_dir_all(root).unwrap();
}
