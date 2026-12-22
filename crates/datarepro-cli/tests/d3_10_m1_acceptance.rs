//! D3-10：独立安装 CLI 后重跑 D1/D2/D3 关口，并核对 S1 三次业务差异。
use datarepro_core::contract::FieldType;
use datarepro_core::rules::{
    CompareContract, DecimalSpec, FieldRuleSpec, IgnoredFieldRule, RoundingMode, TextNormalization,
};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::SystemTime,
};

fn sibling_bin(name: &str) -> PathBuf {
    let mut path = PathBuf::from(env!("CARGO_BIN_EXE_datarepro"));
    path.set_file_name(if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    });
    path
}

fn exe_name(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    }
}

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/synthetic/s1")
}

fn temp_root() -> PathBuf {
    let nonce = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("d3-10-{}-{nonce}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    dir
}

struct Installed {
    cli: PathBuf,
    work: PathBuf,
    user: PathBuf,
}

impl Installed {
    fn setup() -> Self {
        let root = temp_root();
        let install = root.join("install");
        let work = root.join("work dir");
        let user = root.join("user");
        fs::create_dir(&install).unwrap();
        fs::create_dir(&work).unwrap();
        fs::create_dir(&user).unwrap();
        let cli = install.join(exe_name("datarepro"));
        fs::copy(env!("CARGO_BIN_EXE_datarepro"), &cli).unwrap();
        for name in [
            "datarepro-sample-adapter-a",
            "datarepro-sample-adapter-b",
            "datarepro-s3-adapter",
        ] {
            fs::copy(sibling_bin(name), install.join(exe_name(name))).unwrap();
        }
        Self { cli, work, user }
    }

    fn run(&self, args: &[&str], code: i32) -> Value {
        let out = Command::new(&self.cli)
            .current_dir(&self.work)
            .env("PATH", "")
            .env("LOCALAPPDATA", &self.user)
            .env("XDG_DATA_HOME", &self.user)
            .args(args)
            .arg("--json")
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(code), "{args:?} {out:?}");
        serde_json::from_slice(&out.stdout).unwrap()
    }
}

fn write_s1_contract(path: &Path) {
    let mut map = BTreeMap::new();
    for col in [
        "sku",
        "product_name",
        "qty",
        "unit_price",
        "amount",
        "updated_at",
    ] {
        map.insert(col.to_string(), col.to_string());
    }
    let field = |name: &str, field_type: FieldType, decimal: Option<DecimalSpec>| FieldRuleSpec {
        canonical_name: name.into(),
        field_type,
        text_norm: TextNormalization::default(),
        decimal,
        date_format: None,
        null_markers: vec![],
    };
    let decimal = Some(DecimalSpec {
        scale: 2,
        rounding: RoundingMode::HalfUp,
        abs_tolerance: None,
    });
    let contract = CompareContract {
        protocol: 1,
        input_mapping: map.clone(),
        left_mapping: map.clone(),
        right_mapping: map,
        fields: vec![
            field("sku", FieldType::Text, None),
            field("product_name", FieldType::Text, None),
            field("qty", FieldType::Integer, None),
            field("unit_price", FieldType::Decimal, decimal.clone()),
            field("amount", FieldType::Decimal, decimal),
            field("updated_at", FieldType::Text, None),
        ],
        business_keys: vec!["sku".into()],
        ignored_fields: vec![IgnoredFieldRule {
            field: "updated_at".into(),
            reason: "S1 同步时间戳允许忽略".into(),
        }],
        allowed_changes: vec![],
        assertions: vec![],
        protected_target_fields: vec![],
    };
    fs::write(path, serde_json::to_vec_pretty(&contract).unwrap()).unwrap();
}

fn register(app: &Installed, alias: &str, exe: &Path, build: &str) -> PathBuf {
    let body = app.run(
        &[
            "adapter",
            "register",
            "--alias",
            alias,
            "--executable",
            exe.to_str().unwrap(),
            "--build-id",
            build,
            "--format",
            "csv",
            "--supports-reset",
            "--supports-trace",
        ],
        0,
    );
    let pin = app.work.join(format!("{alias}.json"));
    fs::write(
        &pin,
        serde_json::to_vec_pretty(&body["data"]["reference"]).unwrap(),
    )
    .unwrap();
    pin
}

fn business_view(manifest: &Value) -> Value {
    json!({
        "mode": manifest["mode"],
        "status": manifest["status"],
        "outcome": manifest["outcome"],
        "exit_code": manifest["exit_code"],
        "left_commit_status": manifest["left_commit_status"],
        "right_commit_status": manifest["right_commit_status"],
        "left_row_count": manifest["left_snapshot"]["row_count"],
        "right_row_count": manifest["right_snapshot"]["row_count"],
        "identical_keys": manifest["summary"]["identical_keys"],
        "missing_keys": manifest["summary"]["missing_keys"],
        "modified_keys": manifest["summary"]["modified_keys"],
        "added_keys": manifest["summary"]["added_keys"],
        "total_diff_items": manifest["total_diff_items"],
    })
}

fn restore_work_inputs(project: &Path, original: &Path) {
    #[cfg(windows)]
    {
        let work = project.join("work");
        if !work.is_dir() {
            return;
        }
        let perms = original.metadata().unwrap().permissions();
        for dir in fs::read_dir(work).unwrap().flatten() {
            let input = dir.path().join("input.csv");
            if input.is_file() {
                fs::set_permissions(&input, perms.clone()).unwrap();
            }
        }
    }
    #[cfg(not(windows))]
    let _ = (project, original);
}

#[test]
fn m1_installed_cli_reruns_d1_d2_d3_and_rejects_faults() {
    let app = Installed::setup();
    let version = app.run(&["version"], 0);
    assert_eq!(version["data"]["version"], env!("CARGO_PKG_VERSION"));
    println!(
        "installed version={} protocol={}",
        version["data"]["version"], version["data"]["adapter_protocol"]
    );

    fs::copy(fixtures().join("s1_input.csv"), app.work.join("s1.csv")).unwrap();
    fs::copy(
        fixtures().join("s1_output_a.csv"),
        app.work.join("left.csv"),
    )
    .unwrap();
    fs::copy(
        fixtures().join("s1_output_b.csv"),
        app.work.join("right.csv"),
    )
    .unwrap();
    fs::write(app.work.join("seed.dat"), b"fixed seed").unwrap();
    write_s1_contract(&app.work.join("contract.json"));

    app.run(
        &[
            "project", "init", "--dir", "snap", "--name", "snap", "--mode", "snapshot",
        ],
        0,
    );
    app.run(
        &[
            "project", "init", "--dir", "dual", "--name", "dual", "--mode", "dual",
        ],
        0,
    );

    let inspect = app.run(
        &[
            "inspect",
            "--input",
            "s1.csv",
            "--project",
            "snap",
            "--contract",
            "contract.json",
            "--full",
            "--keys",
            "sku",
        ],
        0,
    );
    assert_eq!(inspect["data"]["scope"]["kind"], "full_scan");
    println!(
        "d1 inspect rows={}",
        inspect["data"]["scope"]["scanned_rows"]
    );

    let offline = app.run(
        &[
            "compare",
            "--project",
            "snap",
            "--left",
            "left.csv",
            "--right",
            "right.csv",
            "--contract",
            "contract.json",
        ],
        1,
    );
    assert_eq!(
        offline["data"]["manifest"]["summary"]["identical_keys"],
        998
    );
    assert_eq!(offline["data"]["manifest"]["summary"]["missing_keys"], 1);
    assert_eq!(offline["data"]["manifest"]["summary"]["modified_keys"], 1);
    let offline_run = offline["data"]["manifest"]["run_id"].as_str().unwrap();
    fs::create_dir(app.work.join("offline-report")).unwrap();
    app.run(
        &[
            "report",
            "--project",
            "snap",
            "--run-id",
            offline_run,
            "--out-dir",
            "offline-report",
            "--name",
            "offline",
            "--format",
            "json",
        ],
        0,
    );
    let offline_report: Value =
        serde_json::from_slice(&fs::read(app.work.join("offline-report/offline.json")).unwrap())
            .unwrap();
    assert!(offline_report["limitations"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v.as_str().unwrap().contains("真实导入器试点")
            || v.as_str().unwrap().contains("external_export")));
    println!("d2 offline run={offline_run} identical=998 missing=1 modified=1");

    let install = app.cli.parent().unwrap();
    let left = register(
        &app,
        "sample-a",
        &install.join(exe_name("datarepro-sample-adapter-a")),
        &format!("datarepro-sample-adapter-a@{}", env!("CARGO_PKG_VERSION")),
    );
    let right = register(
        &app,
        "sample-b",
        &install.join(exe_name("datarepro-sample-adapter-b")),
        &format!("datarepro-sample-adapter-b@{}", env!("CARGO_PKG_VERSION")),
    );

    let mut views = Vec::new();
    let mut last_run = String::new();
    for i in 1..=3 {
        let result = app.run(
            &[
                "compare",
                "--project",
                "dual",
                "--input",
                "s1.csv",
                "--seed",
                "seed.dat",
                "--left-adapter",
                left.to_str().unwrap(),
                "--right-adapter",
                right.to_str().unwrap(),
                "--contract",
                "contract.json",
            ],
            1,
        );
        let view = business_view(&result["data"]["manifest"]);
        assert_eq!(view["identical_keys"], 998);
        assert_eq!(view["missing_keys"], 1);
        assert_eq!(view["modified_keys"], 1);
        last_run = result["data"]["manifest"]["run_id"]
            .as_str()
            .unwrap()
            .to_string();
        println!("d3 s1 round={i} run={last_run} view={view}");
        views.push(view);
    }
    assert_eq!(views[0], views[1]);
    assert_eq!(views[1], views[2]);

    fs::create_dir(app.work.join("dual-report")).unwrap();
    app.run(
        &[
            "report",
            "--project",
            "dual",
            "--run-id",
            &last_run,
            "--out-dir",
            "dual-report",
            "--name",
            "dual",
            "--format",
            "json",
        ],
        0,
    );
    let dual_report: Value =
        serde_json::from_slice(&fs::read(app.work.join("dual-report/dual.json")).unwrap()).unwrap();
    assert!(dual_report["limitations"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v.as_str().unwrap().contains("不能代替真实导入器试点")));

    let offline_again = app.run(
        &[
            "compare",
            "--project",
            "snap",
            "--left",
            "left.csv",
            "--right",
            "right.csv",
            "--contract",
            "contract.json",
        ],
        1,
    );
    assert_eq!(
        business_view(&offline_again["data"]["manifest"])["identical_keys"],
        998
    );

    let drift_exe = install.join(exe_name("datarepro-sample-adapter-b"));
    let mut bytes = fs::read(&drift_exe).unwrap();
    bytes.push(0);
    fs::write(&drift_exe, bytes).unwrap();
    let drift_check = app.run(
        &["adapter", "check", "--reference", right.to_str().unwrap()],
        2,
    );
    assert_eq!(drift_check["ok"], false);
    let drifted = app.run(
        &[
            "compare",
            "--project",
            "dual",
            "--input",
            "s1.csv",
            "--seed",
            "seed.dat",
            "--left-adapter",
            left.to_str().unwrap(),
            "--right-adapter",
            right.to_str().unwrap(),
            "--contract",
            "contract.json",
        ],
        2,
    );
    assert_eq!(drifted["ok"], false);
    println!("drift check and compare rejected");

    let s3_timeout_dir = app.work.join("s3-timeout");
    fs::create_dir(&s3_timeout_dir).unwrap();
    let s3_timeout = s3_timeout_dir.join(exe_name("s3"));
    fs::copy(install.join(exe_name("datarepro-s3-adapter")), &s3_timeout).unwrap();
    fs::write(s3_timeout_dir.join("s3.mode"), "timeout").unwrap();
    let timeout_pin = register(&app, "s3-timeout", &s3_timeout, "s3-timeout@0.1.0");
    let timed = app.run(
        &[
            "compare",
            "--project",
            "dual",
            "--input",
            "s1.csv",
            "--seed",
            "seed.dat",
            "--left-adapter",
            left.to_str().unwrap(),
            "--right-adapter",
            timeout_pin.to_str().unwrap(),
            "--contract",
            "contract.json",
            "--timeout-ms",
            "1500",
        ],
        4,
    );
    assert_ne!(timed["exit_code"], 0);
    assert!(timed["data"]["manifest"]["summary"].is_null());
    println!(
        "timeout run={} exit=4",
        timed["data"]["manifest"]["run_id"].as_str().unwrap()
    );

    let s3_trunc_dir = app.work.join("s3-truncate");
    fs::create_dir(&s3_trunc_dir).unwrap();
    let s3_trunc = s3_trunc_dir.join(exe_name("s3"));
    fs::copy(install.join(exe_name("datarepro-s3-adapter")), &s3_trunc).unwrap();
    fs::write(s3_trunc_dir.join("s3.mode"), "truncate").unwrap();
    let trunc_pin = register(&app, "s3-truncate", &s3_trunc, "s3-truncate@0.1.0");
    let truncated = app.run(
        &[
            "compare",
            "--project",
            "dual",
            "--input",
            "s1.csv",
            "--seed",
            "seed.dat",
            "--left-adapter",
            left.to_str().unwrap(),
            "--right-adapter",
            trunc_pin.to_str().unwrap(),
            "--contract",
            "contract.json",
        ],
        3,
    );
    assert_ne!(truncated["exit_code"], 0);
    assert!(truncated["data"]["manifest"]["summary"].is_null());
    println!(
        "truncate run={} exit=3",
        truncated["data"]["manifest"]["run_id"].as_str().unwrap()
    );

    restore_work_inputs(&app.work.join("dual"), &app.work.join("s1.csv"));
    let root = app.work.parent().unwrap().to_path_buf();
    let _ = fs::remove_dir_all(root);
}
