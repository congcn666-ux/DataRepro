//! 独立 Python / Java 包装器接入。核心产品不依赖这两种运行环境。
use chrono::{Duration, Utc};
use datarepro_infra::{
    adapter_process::run_adapter,
    adapter_registry::{AdapterFormat, AdapterRegistry, AdapterSpec},
    adapter_selfcheck::run_self_check,
    commit_accept::accept_invocation_commit,
    invocation::FrozenInputs,
};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

const PY_WRAP: &str = env!("CARGO_BIN_EXE_datarepro-python-wrapper");
const JAVA_WRAP: &str = env!("CARGO_BIN_EXE_datarepro-java-wrapper");
const HEADER: &str = "sku,product_name,qty,unit_price,amount,updated_at\n";

fn wrappers_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/wrappers")
}

fn find_tool(name: &str) -> PathBuf {
    if let Ok(output) = Command::new("where.exe").arg(name).output() {
        if output.status.success() {
            let text = String::from_utf8_lossy(&output.stdout);
            if let Some(line) = text.lines().next() {
                let path = PathBuf::from(line.trim());
                if path.is_file() {
                    return path;
                }
            }
        }
    }
    if let Ok(home) = env::var("JAVA_HOME") {
        let path = PathBuf::from(home).join("bin").join(format!("{name}.exe"));
        if path.is_file() {
            return path;
        }
    }
    let roots = [
        PathBuf::from(r"C:\Program Files\Java"),
        PathBuf::from(r"C:\Program Files\Eclipse Adoptium"),
    ];
    for root in roots {
        if let Ok(entries) = fs::read_dir(root) {
            for entry in entries.flatten() {
                let path = entry.path().join("bin").join(format!("{name}.exe"));
                if path.is_file() {
                    return path;
                }
            }
        }
    }
    panic!("缺少 {name}");
}

fn install_python(dir: &Path) -> PathBuf {
    fs::create_dir_all(dir).unwrap();
    let exe = dir.join("python_wrapper.exe");
    fs::copy(PY_WRAP, &exe).unwrap();
    let python = find_tool("python");
    fs::write(dir.join("python.path"), python.to_string_lossy().as_bytes()).unwrap();
    fs::copy(
        wrappers_root().join("python/product_adapter.py"),
        dir.join("product_adapter.py"),
    )
    .unwrap();
    exe
}

fn install_java(dir: &Path) -> PathBuf {
    fs::create_dir_all(dir).unwrap();
    let exe = dir.join("java_wrapper.exe");
    fs::copy(JAVA_WRAP, &exe).unwrap();
    let java = find_tool("java");
    let javac = find_tool("javac");
    fs::write(dir.join("java.path"), java.to_string_lossy().as_bytes()).unwrap();
    let src = wrappers_root().join("java/ProductAdapter.java");
    // Windows 的 JDK 启动器可能按系统代码页解码参数。
    fs::copy(src, dir.join("ProductAdapter.java")).unwrap();
    fs::create_dir(dir.join("classes")).unwrap();
    let compiled = Command::new(&javac)
        .current_dir(dir)
        .args(["-encoding", "UTF-8", "-d", "classes", "ProductAdapter.java"])
        .status()
        .unwrap();
    assert!(compiled.success(), "javac 失败");
    let packed = Command::new(find_tool("jar"))
        .current_dir(dir)
        .args([
            "cfe",
            "product_adapter.jar",
            "ProductAdapter",
            "-C",
            "classes",
            ".",
        ])
        .status()
        .unwrap();
    assert!(packed.success(), "jar 失败");
    exe
}

fn register(
    alias: &str,
    build: &str,
    exe: &Path,
    deps: &[PathBuf],
) -> datarepro_infra::adapter_registry::AdapterRef {
    AdapterRegistry::open_user()
        .unwrap()
        .register(
            AdapterSpec {
                alias: alias.into(),
                protocol: 1,
                build_id: build.into(),
                formats: [AdapterFormat::Csv].into(),
                supports_reset: true,
                supports_trace: true,
                allowed_env: Default::default(),
            },
            exe,
            deps,
        )
        .unwrap()
        .reference
}

fn driver() {
    let root = env::current_dir().unwrap();
    for key in ["LOCALAPPDATA", "XDG_DATA_HOME"] {
        assert_eq!(PathBuf::from(env::var_os(key).unwrap()), root.join("user"));
    }
    fs::create_dir(root.join("work")).unwrap();
    fs::write(root.join("seed.dat"), b"fixed seed").unwrap();
    let csv = root.join("small.csv");
    fs::write(
        &csv,
        format!("{HEADER}00123,Tea,1,2.00,2.00,2026-01-01T00:00:00Z\n123,Mug,2,3.00,6.00,2026-01-01T00:00:00Z\n"),
    )
    .unwrap();

    let py_dir = root.join("pywrap");
    let py_exe = install_python(&py_dir);
    let python = PathBuf::from(fs::read_to_string(py_dir.join("python.path")).unwrap());
    let py_pin = register(
        "python-wrap",
        "python-product-adapter@1",
        &py_exe,
        &[
            py_dir.join("python.path"),
            py_dir.join("product_adapter.py"),
            python,
        ],
    );

    let java_dir = root.join("javawrap");
    let java_exe = install_java(&java_dir);
    let java = PathBuf::from(fs::read_to_string(java_dir.join("java.path")).unwrap());
    let java_pin = register(
        "java-wrap",
        "java-product-adapter@1",
        &java_exe,
        &[
            java_dir.join("java.path"),
            java_dir.join("product_adapter.jar"),
            java,
        ],
    );

    let inputs = FrozenInputs::freeze(&csv, &root.join("seed.dat")).unwrap();
    let mut records = Vec::new();
    for (label, pin) in [("python", &py_pin), ("java", &java_pin)] {
        let w = inputs
            .prepare(&root, label, Utc::now() + Duration::seconds(30))
            .unwrap();
        let process = run_adapter(&w, pin, 42, &Default::default()).unwrap();
        assert_eq!(process.exit_code, Some(0), "{label} {:?}", process.failure);
        let accepted = accept_invocation_commit(&w, &process, pin).unwrap();
        assert_eq!(accepted.manifest.row_count, 2);
        let body = fs::read_to_string(&accepted.records_path).unwrap();
        println!(
            "{label} {} rows=2 pid={:?} digest={}",
            w.request().invocation_id,
            process.pid,
            accepted.manifest.records_digest
        );
        records.push(body);
        restore(&w, &csv);
    }
    let parse = |raw: &str| {
        raw.lines()
            .map(|line| {
                let v: serde_json::Value = serde_json::from_str(line).unwrap();
                v["fields"].clone()
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(parse(&records[0]), parse(&records[1]));
    println!("python_java comparable rows=2");
}

fn restore(workspace: &datarepro_infra::invocation::InvocationWorkspace, csv: &Path) {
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
fn python_and_java_wrappers_emit_comparable_records() {
    if env::var_os("D3_07_WRAP").is_some() {
        return driver();
    }
    let root = env::temp_dir().join(format!(
        "跨语言包装 {} {}",
        std::process::id(),
        Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    fs::create_dir(&root).unwrap();
    let user = root.join("user");
    let status = Command::new(env::current_exe().unwrap())
        .current_dir(&root)
        .args([
            "--exact",
            "python_and_java_wrappers_emit_comparable_records",
            "--nocapture",
        ])
        .env("LOCALAPPDATA", &user)
        .env("XDG_DATA_HOME", &user)
        .env("D3_07_WRAP", "1")
        .status()
        .unwrap();
    assert!(status.success(), "{status}");
    fs::remove_dir_all(root).unwrap();
}

fn self_check_driver() {
    let root = env::current_dir().unwrap();
    for key in ["LOCALAPPDATA", "XDG_DATA_HOME"] {
        assert_eq!(PathBuf::from(env::var_os(key).unwrap()), root.join("user"));
    }
    fs::create_dir(root.join("work")).unwrap();
    fs::write(root.join("seed.dat"), b"fixed seed").unwrap();
    let empty = root.join("empty.csv");
    let small = root.join("small.csv");
    fs::write(&empty, HEADER).unwrap();
    fs::write(
        &small,
        format!("{HEADER}00123,Tea,1,2.00,2.00,2026-01-01T00:00:00Z\n123,Mug,2,3.00,6.00,2026-01-01T00:00:00Z\n"),
    )
    .unwrap();
    let empty_inputs = FrozenInputs::freeze(&empty, &root.join("seed.dat")).unwrap();
    let small_inputs = FrozenInputs::freeze(&small, &root.join("seed.dat")).unwrap();

    let py_dir = root.join("pywrap");
    let py_exe = install_python(&py_dir);
    let python = PathBuf::from(fs::read_to_string(py_dir.join("python.path")).unwrap());
    let py_pin = register(
        "python-wrap",
        "python-product-adapter@1",
        &py_exe,
        &[
            py_dir.join("python.path"),
            py_dir.join("product_adapter.py"),
            python.clone(),
        ],
    );
    let py_ver = Command::new(&python).arg("--version").output().unwrap();
    println!(
        "python_runtime {}",
        String::from_utf8_lossy(&py_ver.stdout).trim()
    );
    let py_report = run_self_check(&root, &empty_inputs, &small_inputs, &py_pin).unwrap();
    assert!(py_report.stable && py_report.reduction_allowed);
    assert_eq!(py_report.empty_rounds[0].row_count, 0);
    assert_eq!(py_report.small_rounds[0].row_count, 2);
    println!(
        "python_selfcheck empty={}/{} small={}/{} digest={}",
        py_report.empty_rounds[0].invocation_id,
        py_report.empty_rounds[1].invocation_id,
        py_report.small_rounds[0].invocation_id,
        py_report.small_rounds[1].invocation_id,
        py_report.small_rounds[0].records_digest
    );

    let java_dir = root.join("javawrap");
    let java_exe = install_java(&java_dir);
    let java = PathBuf::from(fs::read_to_string(java_dir.join("java.path")).unwrap());
    let java_pin = register(
        "java-wrap",
        "java-product-adapter@1",
        &java_exe,
        &[
            java_dir.join("java.path"),
            java_dir.join("product_adapter.jar"),
            java.clone(),
        ],
    );
    let java_ver = Command::new(&java).arg("-version").output().unwrap();
    println!(
        "java_runtime {}",
        String::from_utf8_lossy(&java_ver.stderr).trim()
    );
    let java_report = run_self_check(&root, &empty_inputs, &small_inputs, &java_pin).unwrap();
    assert!(java_report.stable && java_report.reduction_allowed);
    assert_eq!(java_report.empty_rounds[0].row_count, 0);
    assert_eq!(java_report.small_rounds[0].row_count, 2);
    assert_eq!(
        py_report.small_rounds[0].records_digest,
        java_report.small_rounds[0].records_digest
    );
    println!(
        "java_selfcheck empty={}/{} small={}/{} digest={}",
        java_report.empty_rounds[0].invocation_id,
        java_report.empty_rounds[1].invocation_id,
        java_report.small_rounds[0].invocation_id,
        java_report.small_rounds[1].invocation_id,
        java_report.small_rounds[0].records_digest
    );
    restore_all(&root, &empty);
}

fn restore_all(root: &Path, original: &Path) {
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
fn python_and_java_wrappers_self_check_is_stable() {
    if env::var_os("D3_07_WRAP_SELF").is_some() {
        return self_check_driver();
    }
    let root = env::temp_dir().join(format!(
        "包装自检 {} {}",
        std::process::id(),
        Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    fs::create_dir(&root).unwrap();
    let user = root.join("user");
    let status = Command::new(env::current_exe().unwrap())
        .current_dir(&root)
        .args([
            "--exact",
            "python_and_java_wrappers_self_check_is_stable",
            "--nocapture",
        ])
        .env("LOCALAPPDATA", &user)
        .env("XDG_DATA_HOME", &user)
        .env("D3_07_WRAP_SELF", "1")
        .status()
        .unwrap();
    assert!(status.success(), "{status}");
    fs::remove_dir_all(root).unwrap();
}
