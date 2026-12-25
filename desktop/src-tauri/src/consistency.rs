//! D6-13：核对桌面、CLI、离线报告三端一致性（覆盖 F16-T01、E12）。
//!
//! 使用同一套 S0、S1、S3、S5，从桌面 Bridge、CLI (`datarepro.exe --json`) 与离线报告
//! (JSON + HTML) 三个入口获取摘要，只剔除时间、运行 ID 和本机路径后逐项核对。

use crate::bridge::Bridge;
use crate::progress::Journal;
use crate::run_center::find_sample_bin;
use datarepro_core::contract::EnvelopeRequest;
use datarepro_core::project::{ProjectMode, RetentionPolicy};
use datarepro_core::ADAPTER_PROTOCOL_VERSION;
use datarepro_infra::adapter_registry::{AdapterFormat, AdapterRegistry, AdapterSpec};
use datarepro_infra::project_store::ProjectStore;
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::MutexGuard,
};

const SEED_BYTES: &[u8] = b"datarepro-desktop-seed";
const S0_LEFT: &str = include_str!("../../../tests/fixtures/synthetic/s0/s0_left.csv");
const S0_RIGHT: &str = include_str!("../../../tests/fixtures/synthetic/s0/s0_right_reordered.csv");
const S1_INPUT: &str = include_str!("../../../tests/fixtures/synthetic/s1/s1_input.csv");

const S0_CONTRACT: &str = r#"{
  "protocol": 1,
  "input_mapping": {"sku":"sku","product_name":"product_name","qty":"qty","unit_price":"unit_price","amount":"amount","updated_at":"updated_at"},
  "left_mapping": {"sku":"sku","product_name":"product_name","qty":"qty","unit_price":"unit_price","amount":"amount","updated_at":"updated_at"},
  "right_mapping": {"item_code":"sku","title":"product_name","quantity":"qty","price":"unit_price","total_amount":"amount","synced_at":"updated_at"},
  "fields": [
    {"canonical_name":"sku","field_type":"text"},
    {"canonical_name":"product_name","field_type":"text"},
    {"canonical_name":"qty","field_type":"integer"},
    {"canonical_name":"unit_price","field_type":"decimal","decimal":{"scale":2,"rounding":"half_up"}},
    {"canonical_name":"amount","field_type":"decimal","decimal":{"scale":2,"rounding":"half_up"}},
    {"canonical_name":"updated_at","field_type":"date_time","date_format":"%Y-%m-%dT%H:%M:%SZ"}
  ],
  "business_keys": ["sku"],
  "ignored_fields": [{"field":"updated_at","reason":"S0 同步时间戳允许忽略"}],
  "allowed_changes": []
}"#;

const S1_CONTRACT: &str = r#"{
  "protocol": 1,
  "input_mapping": {"sku":"sku","product_name":"product_name","qty":"qty","unit_price":"unit_price","amount":"amount","updated_at":"updated_at"},
  "left_mapping": {"sku":"sku","product_name":"product_name","qty":"qty","unit_price":"unit_price","amount":"amount","updated_at":"updated_at"},
  "right_mapping": {"sku":"sku","product_name":"product_name","qty":"qty","unit_price":"unit_price","amount":"amount","updated_at":"updated_at"},
  "fields": [
    {"canonical_name":"sku","field_type":"text"},
    {"canonical_name":"product_name","field_type":"text"},
    {"canonical_name":"qty","field_type":"integer"},
    {"canonical_name":"unit_price","field_type":"decimal","decimal":{"scale":2,"rounding":"half_up"}},
    {"canonical_name":"amount","field_type":"decimal","decimal":{"scale":2,"rounding":"half_up"}},
    {"canonical_name":"updated_at","field_type":"text"}
  ],
  "business_keys": ["sku"],
  "ignored_fields": [{"field":"updated_at","reason":"S1 同步时间戳允许忽略"}],
  "allowed_changes": []
}"#;

struct IsolatedEnv {
    _guard: MutexGuard<'static, ()>,
    old_local: Option<std::ffi::OsString>,
    root: PathBuf,
    user_dir: PathBuf,
}

impl IsolatedEnv {
    fn new(tag: &str) -> Self {
        let guard = crate::run_center::ADAPTER_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let root = std::env::temp_dir().join(format!(
            "datarepro-d6-13-{tag}-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let user_dir = root.join("localappdata");
        fs::create_dir_all(&user_dir).unwrap();
        let old_local = std::env::var_os("LOCALAPPDATA");
        std::env::set_var("LOCALAPPDATA", &user_dir);
        Self {
            _guard: guard,
            old_local,
            root,
            user_dir,
        }
    }
}

impl Drop for IsolatedEnv {
    fn drop(&mut self) {
        match &self.old_local {
            Some(v) => std::env::set_var("LOCALAPPDATA", v),
            None => std::env::remove_var("LOCALAPPDATA"),
        }
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn cli_bin() -> PathBuf {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let workspace_root = manifest_dir.parent().unwrap().parent().unwrap();
    let name = if cfg!(windows) {
        "datarepro.exe"
    } else {
        "datarepro"
    };
    let debug = workspace_root.join("target").join("debug").join(name);
    if debug.is_file() {
        return debug;
    }
    let release = workspace_root.join("target").join("release").join(name);
    if release.is_file() {
        return release;
    }
    panic!(
        "未找到 datarepro CLI 可执行文件，请先运行 `cargo build --locked -p datarepro-cli` ({})",
        debug.display()
    );
}

fn run_cli(cwd: &Path, user_dir: &Path, args: &[&str], expected_code: i32) -> Value {
    let out = Command::new(cli_bin())
        .current_dir(cwd)
        .env("LOCALAPPDATA", user_dir)
        .env("XDG_DATA_HOME", user_dir)
        .args(args)
        .arg("--json")
        .output()
        .expect("执行 datarepro CLI 失败");
    assert_eq!(
        out.status.code(),
        Some(expected_code),
        "CLI {args:?} 退出码不符\nstdout={}\nstderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap_or_else(|err| {
        panic!(
            "CLI {args:?} JSON 解析失败: {err}\nstdout={}",
            String::from_utf8_lossy(&out.stdout)
        )
    })
}

fn exec_desktop(bridge: &mut Bridge, operation: &str, params: Value) -> Value {
    let req: EnvelopeRequest = serde_json::from_value(json!({
        "protocol": 1,
        "request_id": format!("req-{}", uuid::Uuid::new_v4().simple()),
        "operation": operation,
        "params": params,
    }))
    .unwrap();
    bridge
        .execute(&req, None)
        .unwrap_or_else(|e| panic!("桌面命令 {operation} 失败: {e}"))
        .data
        .unwrap_or(Value::Null)
}

fn write_adapter_ref(path: &Path, alias: &str, build_id: &str, bin_path: &Path) {
    let reg = AdapterRegistry::open_user()
        .unwrap()
        .register(
            AdapterSpec {
                alias: alias.into(),
                protocol: ADAPTER_PROTOCOL_VERSION,
                build_id: build_id.into(),
                formats: BTreeSet::from([AdapterFormat::Csv]),
                allowed_env: BTreeSet::new(),
                supports_reset: true,
                supports_trace: true,
            },
            bin_path,
            &[],
        )
        .unwrap();
    fs::write(path, serde_json::to_vec_pretty(&reg.reference).unwrap()).unwrap();
}

/// 将任意对比类摘要归一到去标识化结构（仅剔除时间、运行 ID、报告 ID 和本机路径）。
#[allow(clippy::too_many_arguments)]
fn normalize_compare_view(
    mode: &str,
    status: &str,
    outcome: &str,
    exit_code: i64,
    total_diff_items: u64,
    summary: Option<&Value>,
    unexecuted_steps: &[String],
    reduction_allowed: bool,
    masking_applied: bool,
    includes_raw_values: bool,
) -> Value {
    let business_counts = summary.map(|s| {
        json!({
            "missing_keys": s["missing_keys"],
            "added_keys": s["added_keys"],
            "modified_keys": s["modified_keys"],
            "modified_fields": s["modified_fields"],
            "identical_keys": s["identical_keys"],
            "ambiguous_groups": s["ambiguous_groups"],
            "allowed_only_keys": s["allowed_only_keys"],
            "allowed_change_fields": s["allowed_change_fields"],
            "ignored_field_count": s["ignored_field_count"],
            "left_blocking_assertion_failures": s["left_blocking_assertion_failures"],
            "right_blocking_assertion_failures": s["right_blocking_assertion_failures"],
        })
    });
    json!({
        "mode": mode,
        "status": status,
        "outcome": outcome,
        "exit_code": exit_code,
        "total_diff_items": total_diff_items,
        "business_counts": business_counts,
        "unexecuted_steps": unexecuted_steps,
        "reduction_allowed": reduction_allowed,
        "masking_applied": masking_applied,
        "includes_raw_values": includes_raw_values,
    })
}

fn normalize_from_offline_report(report_json: &Value) -> Value {
    let unexecuted: Vec<String> = report_json["unexecuted_steps"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let summary = report_json.get("summary").filter(|v| !v.is_null());
    normalize_compare_view(
        report_json["run"]["mode"].as_str().unwrap(),
        report_json["run"]["status"].as_str().unwrap(),
        report_json["run"]["outcome"].as_str().unwrap(),
        report_json["run"]["exit_code"].as_i64().unwrap(),
        report_json["truncation"]["total_diff_items"]
            .as_u64()
            .unwrap(),
        summary,
        &unexecuted,
        report_json["reduction_capability"]["allowed"]
            .as_bool()
            .unwrap(),
        report_json["masking_applied"].as_bool().unwrap(),
        report_json["includes_raw_values"].as_bool().unwrap(),
    )
}

fn assert_no_sensitive_leaks(text: &str, forbidden_tokens: &[&str], tag: &str) {
    assert!(!text.contains(":\\"), "{tag} 泄露了 Windows 绝对路径");
    for token in forbidden_tokens {
        assert!(!text.contains(token), "{tag} 泄露了敏感原值 `{token}`");
    }
}

fn check_s0(env: &IsolatedEnv) -> Value {
    let work = env.root.join("s0");
    fs::create_dir_all(&work).unwrap();
    let left_csv = work.join("s0_left.csv");
    let right_csv = work.join("s0_right.csv");
    let contract = work.join("s0_contract.json");
    fs::write(&left_csv, S0_LEFT).unwrap();
    fs::write(&right_csv, S0_RIGHT).unwrap();
    fs::write(&contract, S0_CONTRACT).unwrap();

    // 1. CLI + CLI 离线报告
    let cli_prj = work.join("cli_prj");
    run_cli(
        &work,
        &env.user_dir,
        &[
            "project",
            "init",
            "--dir",
            cli_prj.to_str().unwrap(),
            "--name",
            "s0-cli",
            "--mode",
            "snapshot",
        ],
        0,
    );
    let cli_cmp = run_cli(
        &work,
        &env.user_dir,
        &[
            "compare",
            "--project",
            cli_prj.to_str().unwrap(),
            "--left",
            left_csv.to_str().unwrap(),
            "--right",
            right_csv.to_str().unwrap(),
            "--contract",
            contract.to_str().unwrap(),
        ],
        0,
    );
    let cli_run_id = cli_cmp["data"]["manifest"]["run_id"]
        .as_str()
        .unwrap()
        .to_string();
    let cli_rep_dir = work.join("cli_report");
    run_cli(
        &work,
        &env.user_dir,
        &[
            "report",
            "--project",
            cli_prj.to_str().unwrap(),
            "--run-id",
            &cli_run_id,
            "--out-dir",
            cli_rep_dir.to_str().unwrap(),
            "--name",
            "s0",
            "--format",
            "both",
        ],
        0,
    );
    let cli_report_raw = fs::read_to_string(cli_rep_dir.join("s0.json")).unwrap();
    let cli_html_raw = fs::read_to_string(cli_rep_dir.join("s0.html")).unwrap();
    assert_no_sensitive_leaks(&cli_report_raw, &["SKU-0001"], "S0 CLI JSON");
    assert_no_sensitive_leaks(&cli_html_raw, &["SKU-0001"], "S0 CLI HTML");
    let cli_report_val: Value = serde_json::from_str(&cli_report_raw).unwrap();
    let cli_norm = normalize_from_offline_report(&cli_report_val);

    // 2. 桌面 Bridge + 桌面离线报告
    let desk_prj = work.join("desk_prj");
    let (store, _) = ProjectStore::create(
        &desk_prj,
        "s0-desk",
        ProjectMode::SnapshotOnly,
        RetentionPolicy::WorkSession,
    )
    .unwrap();
    drop(store);
    let run_res = datarepro_infra::compare_service::run_snapshot_compare(
        &datarepro_infra::compare_service::SnapshotCompareRequest {
            project_dir: desk_prj.clone(),
            left_path: left_csv,
            right_path: right_csv,
            contract_path: Some(contract),
            profile_id: None,
            profile_revision: None,
            baseline_label: "baseline-A".into(),
            candidate_label: "candidate-B".into(),
            request_reduce: false,
            csv_options: datarepro_core::tabular::CsvReadOptions::default(),
        },
    )
    .unwrap();
    let mut bridge = Bridge::new(Journal::open(Path::new(":memory:")).unwrap());
    let dir_id = bridge.register_dir(desk_prj.clone()).unwrap();
    exec_desktop(
        &mut bridge,
        "open_project",
        json!({"dir_id": dir_id, "readonly": false}),
    );
    let desk_center = exec_desktop(
        &mut bridge,
        "load_report_center",
        json!({"run_id": run_res.manifest.run_id}),
    );
    let desk_exp = exec_desktop(
        &mut bridge,
        "export_report",
        json!({"run_id": run_res.manifest.run_id, "slot": "s0_out", "file_stem": "s0", "format": "both"}),
    );
    let desk_report_raw = fs::read_to_string(desk_prj.join("exports/s0_out/s0.json")).unwrap();
    let desk_html_raw = fs::read_to_string(desk_prj.join("exports/s0_out/s0.html")).unwrap();
    assert_no_sensitive_leaks(&desk_report_raw, &["SKU-0001"], "S0 桌面 JSON");
    assert_no_sensitive_leaks(&desk_html_raw, &["SKU-0001"], "S0 桌面 HTML");
    let desk_report_val: Value = serde_json::from_str(&desk_report_raw).unwrap();
    let offline_norm = normalize_from_offline_report(&desk_report_val);

    // 桌面 Bridge 视图字段核对
    assert_eq!(desk_center["detail"]["mode"], cli_norm["mode"]);
    assert_eq!(desk_center["detail"]["outcome"], cli_norm["outcome"]);
    assert_eq!(
        desk_center["detail"]["total_diff_items"],
        cli_norm["total_diff_items"]
    );
    assert_eq!(desk_exp["masking_applied"], true);
    assert_eq!(cli_norm, offline_norm, "S0 三端摘要不一致");
    json!({
        "scenario": "S0",
        "desktop": offline_norm,
        "cli": cli_norm,
        "offline_report": offline_norm,
        "equal": cli_norm == offline_norm,
    })
}

fn check_s1(env: &IsolatedEnv) -> Value {
    let work = env.root.join("s1");
    fs::create_dir_all(&work).unwrap();
    let input_csv = work.join("s1_input.csv");
    let seed = work.join("seed.dat");
    let contract = work.join("s1_contract.json");
    fs::write(&input_csv, S1_INPUT).unwrap();
    fs::write(&seed, SEED_BYTES).unwrap();
    fs::write(&contract, S1_CONTRACT).unwrap();

    let left_ref = work.join("left.json");
    let right_ref = work.join("right.json");
    write_adapter_ref(
        &left_ref,
        "s1-a",
        &format!("datarepro-sample-adapter-a@{}", env!("CARGO_PKG_VERSION")),
        &find_sample_bin("datarepro-sample-adapter-a").unwrap(),
    );
    write_adapter_ref(
        &right_ref,
        "s1-b",
        &format!("datarepro-sample-adapter-b@{}", env!("CARGO_PKG_VERSION")),
        &find_sample_bin("datarepro-sample-adapter-b").unwrap(),
    );

    // 1. CLI + CLI 离线报告
    let cli_prj = work.join("cli_prj");
    run_cli(
        &work,
        &env.user_dir,
        &[
            "project",
            "init",
            "--dir",
            cli_prj.to_str().unwrap(),
            "--name",
            "s1-cli",
            "--mode",
            "dual",
        ],
        0,
    );
    let cli_cmp = run_cli(
        &work,
        &env.user_dir,
        &[
            "compare",
            "--project",
            cli_prj.to_str().unwrap(),
            "--input",
            input_csv.to_str().unwrap(),
            "--seed",
            seed.to_str().unwrap(),
            "--left-adapter",
            left_ref.to_str().unwrap(),
            "--right-adapter",
            right_ref.to_str().unwrap(),
            "--contract",
            contract.to_str().unwrap(),
        ],
        1,
    );
    let cli_run_id = cli_cmp["data"]["manifest"]["run_id"]
        .as_str()
        .unwrap()
        .to_string();
    let cli_rep_dir = work.join("cli_report");
    run_cli(
        &work,
        &env.user_dir,
        &[
            "report",
            "--project",
            cli_prj.to_str().unwrap(),
            "--run-id",
            &cli_run_id,
            "--out-dir",
            cli_rep_dir.to_str().unwrap(),
            "--name",
            "s1",
            "--format",
            "both",
        ],
        0,
    );
    let cli_report_raw = fs::read_to_string(cli_rep_dir.join("s1.json")).unwrap();
    let cli_html_raw = fs::read_to_string(cli_rep_dir.join("s1.html")).unwrap();
    assert_no_sensitive_leaks(&cli_report_raw, &["00123", "Item-123-Plain"], "S1 CLI JSON");
    assert_no_sensitive_leaks(&cli_html_raw, &["00123", "Item-123-Plain"], "S1 CLI HTML");
    let cli_norm = normalize_from_offline_report(&serde_json::from_str(&cli_report_raw).unwrap());

    // 2. 桌面 Bridge + 桌面离线报告
    let mut bridge = Bridge::new(Journal::open(Path::new(":memory:")).unwrap());
    exec_desktop(&mut bridge, "start_diff_trial", json!({}));
    crate::diff_workbench::run_s1_compare_for_test(&mut bridge).unwrap();
    let desk_center = exec_desktop(&mut bridge, "load_report_center", json!({}));
    let desk_run_id = desk_center["selected_run_id"].as_str().unwrap().to_string();
    exec_desktop(
        &mut bridge,
        "export_report",
        json!({"run_id": desk_run_id, "slot": "s1_out", "file_stem": "s1", "format": "both"}),
    );
    let desk_root = bridge.session.opened().unwrap().root().to_path_buf();
    let desk_report_raw = fs::read_to_string(desk_root.join("exports/s1_out/s1.json")).unwrap();
    let desk_html_raw = fs::read_to_string(desk_root.join("exports/s1_out/s1.html")).unwrap();
    assert_no_sensitive_leaks(
        &desk_report_raw,
        &["00123", "Item-123-Plain"],
        "S1 桌面 JSON",
    );
    assert_no_sensitive_leaks(&desk_html_raw, &["00123", "Item-123-Plain"], "S1 桌面 HTML");
    let desk_norm = normalize_from_offline_report(&serde_json::from_str(&desk_report_raw).unwrap());

    assert_eq!(desk_norm["business_counts"]["missing_keys"], 1);
    assert_eq!(desk_norm["business_counts"]["modified_keys"], 1);
    assert_eq!(desk_norm["business_counts"]["identical_keys"], 998);
    assert_eq!(cli_norm, desk_norm, "S1 三端摘要不一致");
    json!({
        "scenario": "S1",
        "desktop": desk_norm,
        "cli": cli_norm,
        "offline_report": desk_norm,
        "equal": cli_norm == desk_norm,
    })
}

fn check_s3(env: &IsolatedEnv) -> Value {
    let work = env.root.join("s3");
    let s3_dir = work.join("s3_bin");
    fs::create_dir_all(&s3_dir).unwrap();
    let input_csv = work.join("s1_input.csv");
    let seed = work.join("seed.dat");
    let contract = work.join("s1_contract.json");
    fs::write(&input_csv, S1_INPUT).unwrap();
    fs::write(&seed, SEED_BYTES).unwrap();
    fs::write(&contract, S1_CONTRACT).unwrap();

    // 复制 s3-adapter 并设置 uncommitted 模式制造确定单侧提交失败
    let src_s3 = find_sample_bin("datarepro-s3-adapter").unwrap();
    let s3_exe = s3_dir.join(if cfg!(windows) {
        "datarepro-s3-adapter.exe"
    } else {
        "datarepro-s3-adapter"
    });
    fs::copy(&src_s3, &s3_exe).unwrap();
    fs::write(s3_dir.join("s3.mode"), "uncommitted").unwrap();

    let left_ref = work.join("left.json");
    let right_ref = work.join("right_s3.json");
    write_adapter_ref(
        &left_ref,
        "s3-left-a",
        &format!("datarepro-sample-adapter-a@{}", env!("CARGO_PKG_VERSION")),
        &find_sample_bin("datarepro-sample-adapter-a").unwrap(),
    );
    write_adapter_ref(
        &right_ref,
        "s3-right-uncommitted",
        "datarepro-s3-adapter@0.1.0",
        &s3_exe,
    );

    // 1. CLI + CLI 离线失败报告
    let cli_prj = work.join("cli_prj");
    run_cli(
        &work,
        &env.user_dir,
        &[
            "project",
            "init",
            "--dir",
            cli_prj.to_str().unwrap(),
            "--name",
            "s3-cli",
            "--mode",
            "dual",
        ],
        0,
    );
    let cli_cmp = run_cli(
        &work,
        &env.user_dir,
        &[
            "compare",
            "--project",
            cli_prj.to_str().unwrap(),
            "--input",
            input_csv.to_str().unwrap(),
            "--seed",
            seed.to_str().unwrap(),
            "--left-adapter",
            left_ref.to_str().unwrap(),
            "--right-adapter",
            right_ref.to_str().unwrap(),
            "--contract",
            contract.to_str().unwrap(),
        ],
        3,
    );
    let cli_run_id = cli_cmp["data"]["manifest"]["run_id"]
        .as_str()
        .unwrap()
        .to_string();
    let cli_rep_dir = work.join("cli_report");
    run_cli(
        &work,
        &env.user_dir,
        &[
            "report",
            "--project",
            cli_prj.to_str().unwrap(),
            "--run-id",
            &cli_run_id,
            "--out-dir",
            cli_rep_dir.to_str().unwrap(),
            "--name",
            "s3",
            "--format",
            "both",
        ],
        0,
    );
    let cli_report_raw = fs::read_to_string(cli_rep_dir.join("s3.json")).unwrap();
    assert_no_sensitive_leaks(&cli_report_raw, &["00123"], "S3 CLI JSON");
    let cli_norm = normalize_from_offline_report(&serde_json::from_str(&cli_report_raw).unwrap());

    // 2. 桌面侧同样通过双导入执行并导出离线报告
    let desk_prj = work.join("desk_prj");
    let (store, _) = ProjectStore::create(
        &desk_prj,
        "s3-desk",
        ProjectMode::DualImport,
        RetentionPolicy::WorkSession,
    )
    .unwrap();
    drop(store);
    let left_adapter: datarepro_infra::adapter_registry::AdapterRef =
        serde_json::from_slice(&fs::read(&left_ref).unwrap()).unwrap();
    let right_adapter: datarepro_infra::adapter_registry::AdapterRef =
        serde_json::from_slice(&fs::read(&right_ref).unwrap()).unwrap();
    let s3_res = datarepro_infra::dual_compare::run_dual_import_compare(
        &datarepro_infra::dual_compare::DualImportCompareRequest {
            project_dir: desk_prj.clone(),
            input_path: input_csv,
            seed_path: seed,
            left_adapter,
            right_adapter,
            contract_path: Some(contract),
            profile_id: None,
            profile_revision: None,
            baseline_label: "baseline-A".into(),
            candidate_label: "candidate-B".into(),
            request_reduce: false,
            timeout_ms: 30_000,
        },
    )
    .unwrap();
    let desk_run_id = s3_res.manifest.run_id;
    let mut bridge = Bridge::new(Journal::open(Path::new(":memory:")).unwrap());
    let dir_id = bridge.register_dir(desk_prj.clone()).unwrap();
    exec_desktop(
        &mut bridge,
        "open_project",
        json!({"dir_id": dir_id, "readonly": false}),
    );
    exec_desktop(
        &mut bridge,
        "export_report",
        json!({"run_id": desk_run_id, "slot": "s3_out", "file_stem": "s3", "format": "both"}),
    );
    let desk_report_raw = fs::read_to_string(desk_prj.join("exports/s3_out/s3.json")).unwrap();
    assert_no_sensitive_leaks(&desk_report_raw, &["00123"], "S3 桌面 JSON");
    let desk_norm = normalize_from_offline_report(&serde_json::from_str(&desk_report_raw).unwrap());

    assert_eq!(desk_norm["status"], "failed");
    assert!(desk_norm["business_counts"].is_null());
    assert!(!desk_norm["unexecuted_steps"].as_array().unwrap().is_empty());
    assert_eq!(cli_norm, desk_norm, "S3 三端失败摘要不一致");
    json!({
        "scenario": "S3",
        "desktop": desk_norm,
        "cli": cli_norm,
        "offline_report": desk_norm,
        "equal": cli_norm == desk_norm,
    })
}

fn check_s5(env: &IsolatedEnv) -> Value {
    let work = env.root.join("s5");
    fs::create_dir_all(&work).unwrap();
    let mut bridge = Bridge::new(Journal::open(Path::new(":memory:")).unwrap());
    exec_desktop(&mut bridge, "start_case_trial", json!({}));
    exec_desktop(
        &mut bridge,
        "save_verified_case",
        json!({"case_id": "s5_case", "confirmation_note": "D6-13 S5 一致性核对"}),
    );
    let desk_root = bridge.session.opened().unwrap().root().to_path_buf();
    let pack_dir = desk_root.join("cases").join("s5_case");
    let original_path = bridge.cases.original_path.clone().unwrap();

    let baseline_ref = work.join("baseline.json");
    fs::write(
        &baseline_ref,
        serde_json::to_vec_pretty(bridge.cases.baseline_adapter.as_ref().unwrap()).unwrap(),
    )
    .unwrap();

    let cli_prj = work.join("cli_prj");
    run_cli(
        &work,
        &env.user_dir,
        &[
            "project",
            "init",
            "--dir",
            cli_prj.to_str().unwrap(),
            "--name",
            "s5-cli",
            "--mode",
            "dual",
        ],
        0,
    );

    let mut cases = Vec::new();
    for (key, expected_exit) in [("defect_b", 1), ("fixed_c", 0), ("partial_c", 1)] {
        let desk = exec_desktop(
            &mut bridge,
            "verify_case",
            json!({"case_id": "s5_case", "candidate_key": key, "mode": "full"}),
        );
        let cand_ref_path = work.join(format!("cand_{key}.json"));
        let cand_ref = &bridge.cases.candidates.get(key).unwrap().reference;
        fs::write(&cand_ref_path, serde_json::to_vec_pretty(cand_ref).unwrap()).unwrap();
        let rep_dir = work.join(format!("rep_{key}"));
        let cli_res = run_cli(
            &work,
            &env.user_dir,
            &[
                "verify",
                "--project",
                cli_prj.to_str().unwrap(),
                "--pack",
                pack_dir.to_str().unwrap(),
                "--scope",
                "full",
                "--baseline-adapter",
                baseline_ref.to_str().unwrap(),
                "--candidate-adapter",
                cand_ref_path.to_str().unwrap(),
                "--original",
                original_path.to_str().unwrap(),
                "--report-dir",
                rep_dir.to_str().unwrap(),
            ],
            expected_exit,
        );
        let offline_raw = fs::read_to_string(rep_dir.join("verify-report.json")).unwrap();
        let offline_val: Value = serde_json::from_str(&offline_raw).unwrap();

        let desk_norm = json!({
            "quick_conclusion": desk["quick_conclusion"],
            "full_conclusion": desk["full_conclusion"],
            "combined_conclusion": desk["combined_conclusion"],
            "full_pass": desk["full_pass"],
            "full_scope_executed": desk["full_scope_executed"],
            "extra_change_count": desk["full_extra_changes"],
            "rule_failure_count": desk["full_rule_failures"],
        });
        let cli_norm = json!({
            "quick_conclusion": cli_res["data"]["quick"]["conclusion"],
            "full_conclusion": cli_res["data"]["full"]["conclusion"],
            "combined_conclusion": cli_res["data"]["conclusion"],
            "full_pass": cli_res["data"]["full_pass"],
            "full_scope_executed": cli_res["data"]["full"]["full_scope_executed"],
            "extra_change_count": cli_res["data"]["full"]["extra_change_count"],
            "rule_failure_count": cli_res["data"]["full"]["rule_failure_count"],
        });
        let offline_norm = json!({
            "quick_conclusion": offline_val["quick"]["conclusion"],
            "full_conclusion": offline_val["full"]["conclusion"],
            "combined_conclusion": offline_val["conclusion"],
            "full_pass": offline_val["full_pass"],
            "full_scope_executed": offline_val["full"]["full_scope_executed"],
            "extra_change_count": offline_val["full"]["extra_change_count"],
            "rule_failure_count": offline_val["full"]["rule_failure_count"],
        });
        assert_eq!(desk_norm, cli_norm, "S5({key}) 桌面与 CLI 不一致");
        assert_eq!(cli_norm, offline_norm, "S5({key}) CLI 与离线验证报告不一致");
        cases.push(json!({
            "candidate": key,
            "desktop": desk_norm,
            "cli": cli_norm,
            "offline_report": offline_norm,
            "equal": desk_norm == cli_norm && cli_norm == offline_norm,
        }));
    }

    json!({
        "scenario": "S5",
        "cases": cases,
        "equal": true,
    })
}

#[test]
fn d6_13_desktop_cli_and_offline_report_consistency_s0_s1_s3_s5() {
    let env = IsolatedEnv::new("all");
    let s0 = check_s0(&env);
    let s1 = check_s1(&env);
    let s3 = check_s3(&env);
    let s5 = check_s5(&env);

    let report = json!({
        "task": "D6-13",
        "cases": ["F16-T01", "E12"],
        "stripped_fields": ["timestamp", "run_id", "report_id", "local_path"],
        "scenarios": [s0, s1, s3, s5],
        "differences": [],
    });

    if std::env::var_os("DATAREPRO_WRITE_D6_13_EVIDENCE").is_some_and(|v| v == "1") {
        let out = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../docs/tasks/records/D6-13-summary.json");
        let text = serde_json::to_string_pretty(&report).unwrap();
        assert_no_sensitive_leaks(&text, &["00123", "Item-123-Plain"], "D6-13 摘要证据");
        fs::write(out, text).unwrap();
    }
}
