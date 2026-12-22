//! 用样例适配器 A 做空表和小表两轮自检。
use chrono::Utc;
use datarepro_infra::{
    adapter_registry::{AdapterFormat, AdapterRegistry, AdapterSpec},
    adapter_selfcheck::run_self_check,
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
    let empty = root.join("empty.csv");
    let small = root.join("small.csv");
    fs::write(&empty, HEADER).unwrap();
    fs::write(
        &small,
        format!(
            "{HEADER}00123,Tea,1,2.00,2.00,2026-01-01T00:00:00Z\n123,Mug,2,3.00,6.00,2026-01-01T00:00:00Z\n"
        ),
    )
    .unwrap();
    let empty_inputs = FrozenInputs::freeze(&empty, &root.join("seed.dat")).unwrap();
    let small_inputs = FrozenInputs::freeze(&small, &root.join("seed.dat")).unwrap();
    let report = run_self_check(&root, &empty_inputs, &small_inputs, &pin).unwrap();
    assert!(report.stable && report.reduction_allowed && report.reset_declared);
    assert!(report.diffs.is_empty());
    assert_eq!(report.empty_rounds[0].row_count, 0);
    assert_eq!(report.empty_rounds[1].row_count, 0);
    assert_eq!(report.small_rounds[0].row_count, 2);
    assert_eq!(
        report.small_rounds[0].records_digest,
        report.small_rounds[1].records_digest
    );
    assert_ne!(
        report.empty_rounds[0].invocation_id,
        report.empty_rounds[1].invocation_id
    );
    assert_ne!(
        report.small_rounds[0].invocation_id,
        report.small_rounds[1].invocation_id
    );
    println!(
        "sample_a empty={}/{} small={}/{} digest={}",
        report.empty_rounds[0].invocation_id,
        report.empty_rounds[1].invocation_id,
        report.small_rounds[0].invocation_id,
        report.small_rounds[1].invocation_id,
        report.small_rounds[0].records_digest
    );
    restore_inputs(&root, &empty);
}

fn restore_inputs(root: &std::path::Path, original: &std::path::Path) {
    #[cfg(windows)]
    {
        let perms = original.metadata().unwrap().permissions();
        for dir in fs::read_dir(root.join("work")).unwrap().flatten() {
            let input = dir.path().join("input.csv");
            if input.is_file() {
                fs::set_permissions(&input, perms.clone()).unwrap();
            }
        }
    }
    #[cfg(not(windows))]
    let _ = (root, original);
}

#[test]
fn sample_adapter_a_self_check_is_stable() {
    if env::var_os("D3_07_SAMPLE").is_some() {
        return driver();
    }
    let root = env::temp_dir().join(format!(
        "样例自检 {} {}",
        std::process::id(),
        Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    fs::create_dir(&root).unwrap();
    let user = root.join("user");
    let status = Command::new(env::current_exe().unwrap())
        .current_dir(&root)
        .args([
            "--exact",
            "sample_adapter_a_self_check_is_stable",
            "--nocapture",
        ])
        .env("LOCALAPPDATA", &user)
        .env("XDG_DATA_HOME", &user)
        .env("D3_07_SAMPLE", "1")
        .status()
        .unwrap();
    assert!(status.success(), "{status}");
    fs::remove_dir_all(root).unwrap();
}
