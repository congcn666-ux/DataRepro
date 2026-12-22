//! 用固定样例适配器 A 跑真实提交，再走清单验收。
use chrono::{Duration, Utc};
use datarepro_core::contract::{CommitStatus, SnapshotSourceKind};
use datarepro_infra::{
    adapter_process::run_adapter,
    adapter_registry::{AdapterFormat, AdapterRegistry, AdapterSpec},
    commit_accept::accept_invocation_commit,
    invocation::FrozenInputs,
};
use std::{env, fs, path::PathBuf, process::Command};

const A: &str = env!("CARGO_BIN_EXE_datarepro-sample-adapter-a");
const HEADER: &str = "sku,product_name,qty,unit_price,amount,updated_at\n";

fn driver() {
    let root = env::current_dir().unwrap();
    for key in ["LOCALAPPDATA", "XDG_DATA_HOME"] {
        assert_eq!(PathBuf::from(env::var_os(key).unwrap()), root.join("user"));
    }
    let pin = AdapterRegistry::open_user()
        .unwrap()
        .register(
            AdapterSpec {
                alias: "sample-a".into(),
                protocol: 1,
                build_id: format!("datarepro-sample-adapter-a@{}", env!("CARGO_PKG_VERSION")),
                formats: [AdapterFormat::Csv].into(),
                supports_reset: true,
                supports_trace: true,
                allowed_env: Default::default(),
            },
            PathBuf::from(A).as_path(),
            &[],
        )
        .unwrap()
        .reference;
    fs::create_dir(root.join("work")).unwrap();
    fs::write(root.join("seed.dat"), b"fixed seed").unwrap();

    let csv = root.join("two.csv");
    fs::write(
        &csv,
        format!(
            "{HEADER}00123,Tea,1,2.00,2.00,2026-01-01T00:00:00Z\n123,Mug,2,3.00,6.00,2026-01-01T00:00:00Z\n"
        ),
    )
    .unwrap();
    let inputs = FrozenInputs::freeze(&csv, &root.join("seed.dat")).unwrap();
    let w = inputs
        .prepare(&root, "s1", Utc::now() + Duration::seconds(30))
        .unwrap();
    let process = run_adapter(&w, &pin, 42, &Default::default()).unwrap();
    assert_eq!(process.exit_code, Some(0));
    assert!(process.failure.is_none());
    let accepted = accept_invocation_commit(&w, &process, &pin).unwrap();
    assert_eq!(accepted.manifest.row_count, 2);
    assert_eq!(
        accepted.manifest.source_kind,
        SnapshotSourceKind::CommittedImport
    );
    assert_eq!(accepted.manifest.commit_status, CommitStatus::Committed);
    println!(
        "real_a {} rows=2 pid={:?}",
        w.request().invocation_id,
        process.pid
    );
    restore(&w, &csv);

    let empty = root.join("empty.csv");
    fs::write(&empty, HEADER).unwrap();
    let empty_inputs = FrozenInputs::freeze(&empty, &root.join("seed.dat")).unwrap();
    let empty_w = empty_inputs
        .prepare(&root, "empty", Utc::now() + Duration::seconds(30))
        .unwrap();
    let empty_process = run_adapter(&empty_w, &pin, 42, &Default::default()).unwrap();
    let empty_accepted = accept_invocation_commit(&empty_w, &empty_process, &pin).unwrap();
    assert_eq!(empty_accepted.manifest.row_count, 0);
    println!(
        "real_a_zero {} rows=0 pid={:?}",
        empty_w.request().invocation_id,
        empty_process.pid
    );
    restore(&empty_w, &empty);
}

fn restore(workspace: &datarepro_infra::invocation::InvocationWorkspace, csv: &std::path::Path) {
    #[cfg(windows)]
    fs::set_permissions(
        &workspace.request().input_path,
        csv.metadata().unwrap().permissions(),
    )
    .unwrap();
    #[cfg(not(windows))]
    let _ = (workspace, csv);
}

#[test]
fn real_sample_adapter_a_commit_is_accepted() {
    if env::var_os("D3_06_REAL").is_some() {
        return driver();
    }
    let root = env::temp_dir().join(format!(
        "真实提交 {} {}",
        std::process::id(),
        Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    fs::create_dir(&root).unwrap();
    let user = root.join("user");
    let status = Command::new(env::current_exe().unwrap())
        .current_dir(&root)
        .args([
            "--exact",
            "real_sample_adapter_a_commit_is_accepted",
            "--nocapture",
        ])
        .env("LOCALAPPDATA", &user)
        .env("XDG_DATA_HOME", &user)
        .env("D3_06_REAL", "1")
        .status()
        .unwrap();
    assert!(status.success(), "{status}");
    fs::remove_dir_all(root).unwrap();
}
