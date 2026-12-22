//! 独立测试程序自身兼作登记探针，以真实进程验证参数、管道和退出状态。
use chrono::{Duration, Utc};
use datarepro_core::contract::{parse_and_validate_request, ErrorCategory};
use datarepro_infra::{
    adapter_process::{run_adapter, run_with_limits, LineKind, ProcessLimits, ProcessResult},
    adapter_registry::{AdapterFormat, AdapterRegistry, AdapterSpec},
    invocation::FrozenInputs,
};
use std::{
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::{self, Command},
};

fn probe(path: &Path) {
    let request = parse_and_validate_request(&fs::read_to_string(path).unwrap()).unwrap();
    assert!(request.input_path.contains("测试 空格"));
    assert_eq!(
        fs::read_to_string(&request.input_path).unwrap(),
        "sku\n00123\n"
    );
    fs::write(
        Path::new(&request.output_dir).join("proof"),
        &request.invocation_id,
    )
    .unwrap();
    match request.profile_ref.as_str() {
        "quiet" => (),
        #[cfg(windows)]
        "tree_timeout" | "tree_cancel" | "parent_exits" => {
            // parent_exits 特意让父进程先退出。测试驱动在独立作业外持有父子句柄并等待两者结束。
            #[allow(clippy::zombie_processes)]
            let mut sleeper = Command::new(env::current_exe().unwrap())
                .arg("--sleeper")
                .spawn()
                .unwrap();
            fs::write(
                "tree.tmp",
                serde_json::to_vec(&[process::id(), sleeper.id()]).unwrap(),
            )
            .unwrap();
            fs::rename("tree.tmp", "tree.json").unwrap();
            if request.profile_ref == "parent_exits" {
                for _ in 0..200 {
                    if Path::new("observed").exists() {
                        return;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
            }
            sleeper.wait().unwrap();
        }
        "cooperate" => {
            while !Path::new("cancel.request").exists() {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            fs::write("ack", b"done").unwrap();
        }
        #[cfg(windows)]
        "hold_pipe" => {
            use std::os::windows::io::AsRawHandle;
            // 把本进程标准输出句柄交给测试驱动复制。驱动在作业外继续持有写端，
            // 用来模拟回收后仍无法确认管道排空的隔离路径。
            let handle = io::stdout().as_raw_handle() as usize;
            fs::write("pipe.handle", format!("{} {handle}", process::id())).unwrap();
            loop {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        }
        "fail" => {
            eprintln!("ERROR: SECRET-ROW");
            process::exit(17);
        }
        "flood" => {
            let line = format!("INFO {} SECRET-ROW\n", "x".repeat(4096));
            let mut out = io::stdout().lock();
            let mut err = io::stderr().lock();
            for _ in 0..512 {
                out.write_all(line.as_bytes()).unwrap();
                err.write_all(line.as_bytes()).unwrap();
            }
            out.flush().unwrap();
            err.flush().unwrap();
        }
        _ => panic!("未知测试场景"),
    }
}

#[cfg(windows)]
fn verify_tree(
    root: &Path,
    inputs: &FrozenInputs,
    pin: &datarepro_infra::adapter_registry::AdapterRef,
    csv: &Path,
) {
    use std::{
        os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
        thread,
        time::{Duration as Span, Instant},
    };
    use windows_sys::Win32::{
        Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT},
        System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE},
    };
    let mut control = Command::new(env::current_exe().unwrap())
        .arg("--sleeper")
        .spawn()
        .unwrap();
    for scenario in ["tree_timeout", "tree_cancel", "parent_exits"] {
        let w = inputs
            .prepare(root, scenario, Utc::now() + Duration::seconds(30))
            .unwrap();
        let limits = ProcessLimits {
            timeout: Span::from_millis(if scenario == "tree_cancel" {
                5000
            } else {
                1200
            }),
            grace: Span::from_millis(150),
        };
        thread::scope(|scope| {
            let runner =
                scope.spawn(|| run_with_limits(&w, pin, 42, &Default::default(), limits).unwrap());
            let start = Instant::now();
            let pids = w.root().join("work/tree.json");
            while !pids.exists() {
                assert!(start.elapsed() < Span::from_secs(5) && !runner.is_finished());
                thread::sleep(Span::from_millis(5));
            }
            let ids: [u32; 2] = serde_json::from_slice(&fs::read(pids).unwrap()).unwrap();
            let handles = ids.map(|id| {
                // SAFETY: 仅持有本次探针进程的等待权限，不通过 PID 结束进程。
                unsafe {
                    let raw = OpenProcess(PROCESS_SYNCHRONIZE, 0, id);
                    assert!(!raw.is_null());
                    let handle = OwnedHandle::from_raw_handle(raw);
                    assert_eq!(WaitForSingleObject(raw, 0), WAIT_TIMEOUT);
                    handle
                }
            });
            assert!(control.try_wait().unwrap().is_none());
            fs::write(w.root().join("work/observed"), b"").unwrap();
            if scenario == "tree_cancel" {
                assert!(w.request_cancel().unwrap());
                assert!(!w.request_cancel().unwrap());
            }
            let result = runner.join().unwrap();
            for handle in handles {
                // SAFETY: 两个句柄都在进程存活时取得，直到等待完成才关闭。
                assert_eq!(
                    unsafe { WaitForSingleObject(handle.as_raw_handle(), 1000) },
                    WAIT_OBJECT_0
                );
            }
            assert_eq!(result.pid, Some(ids[0]));
            assert!(result.forced && !result.quarantined);
            assert!(w.root().join("work/cancel.request").is_file());
            assert!(result.elapsed_ms >= 150 && result.elapsed_ms < 4000);
            assert_eq!(
                result.failure.unwrap().category,
                if scenario == "tree_cancel" {
                    ErrorCategory::Cancelled
                } else {
                    ErrorCategory::Timeout
                }
            );
            if scenario == "parent_exits" {
                assert_eq!(result.exit_code, Some(0));
            }
            assert!(!w.request_cancel().unwrap());
            assert!(run_adapter(&w, pin, 42, &Default::default()).is_err());
            assert!(control.try_wait().unwrap().is_none());
            println!(
                "{scenario} {} tree={ids:?} stopped control={} alive elapsed={}ms",
                result.invocation_id,
                control.id(),
                result.elapsed_ms
            );
        });
        fs::set_permissions(
            &w.request().input_path,
            csv.metadata().unwrap().permissions(),
        )
        .unwrap();
    }
    control.kill().unwrap();
    control.wait().unwrap();
}

#[cfg(windows)]
fn verify_quarantine(
    root: &Path,
    inputs: &FrozenInputs,
    pin: &datarepro_infra::adapter_registry::AdapterRef,
    csv: &Path,
) {
    use datarepro_infra::invocation::InvocationError;
    use std::{
        os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
        thread,
        time::{Duration as Span, Instant},
    };
    use windows_sys::Win32::{
        Foundation::{DuplicateHandle, DUPLICATE_SAME_ACCESS, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT},
        System::Threading::{
            GetCurrentProcess, OpenProcess, WaitForSingleObject, PROCESS_DUP_HANDLE,
            PROCESS_SYNCHRONIZE,
        },
    };
    let w = inputs
        .prepare(root, "hold_pipe", Utc::now() + Duration::seconds(30))
        .unwrap();
    let limits = ProcessLimits {
        timeout: Span::from_millis(2500),
        grace: Span::from_millis(150),
    };
    thread::scope(|scope| {
        let runner =
            scope.spawn(|| run_with_limits(&w, pin, 42, &Default::default(), limits).unwrap());
        let start = Instant::now();
        let marker = w.root().join("work/pipe.handle");
        while !marker.exists() {
            assert!(start.elapsed() < Span::from_secs(5) && !runner.is_finished());
            thread::sleep(Span::from_millis(5));
        }
        let text = fs::read_to_string(&marker).unwrap();
        let mut parts = text.split_whitespace();
        let pid: u32 = parts.next().unwrap().parse().unwrap();
        let remote: usize = parts.next().unwrap().parse().unwrap();
        // SAFETY: 只复制本次探针的标准输出写端，并保留到监管返回之后。
        let (held, waiter) = unsafe {
            let process = OpenProcess(PROCESS_DUP_HANDLE | PROCESS_SYNCHRONIZE, 0, pid);
            assert!(!process.is_null());
            let process = OwnedHandle::from_raw_handle(process);
            let mut local: HANDLE = std::ptr::null_mut();
            assert_ne!(
                DuplicateHandle(
                    process.as_raw_handle(),
                    remote as HANDLE,
                    GetCurrentProcess(),
                    &mut local,
                    0,
                    0,
                    DUPLICATE_SAME_ACCESS,
                ),
                0
            );
            assert!(!local.is_null());
            assert_eq!(
                WaitForSingleObject(process.as_raw_handle(), 0),
                WAIT_TIMEOUT
            );
            (OwnedHandle::from_raw_handle(local), process)
        };
        let result = runner.join().unwrap();
        assert_eq!(
            unsafe { WaitForSingleObject(waiter.as_raw_handle(), 1000) },
            WAIT_OBJECT_0
        );
        drop(held);
        assert_eq!(result.pid, Some(pid));
        assert!(result.forced && result.quarantined);
        assert!(w.root().join("QUARANTINED").is_file());
        assert!(w.root().is_dir());
        let diagnostic = result.failure.as_ref().unwrap();
        assert_eq!(diagnostic.category, ErrorCategory::Timeout);
        assert!(diagnostic.message.contains("工作区已隔离"));
        let raw = fs::read_to_string(w.root().join("process.json")).unwrap();
        assert!(raw.contains("\"quarantined\": true"));
        assert!(!w.request_cancel().unwrap());
        assert!(matches!(
            run_adapter(&w, pin, 42, &Default::default()),
            Err(InvocationError::Invalid("工作区已隔离，禁止复用"))
        ));
        assert!(matches!(
            w.prepare_command(pin, 42, &Default::default()),
            Err(InvocationError::Invalid("工作区已隔离，禁止复用"))
        ));
        println!(
            "hold_pipe {} pid={pid} quarantined elapsed={}ms dir kept",
            result.invocation_id, result.elapsed_ms
        );
    });
    fs::set_permissions(
        &w.request().input_path,
        csv.metadata().unwrap().permissions(),
    )
    .unwrap();
}

fn driver() {
    let root = env::current_dir().unwrap();
    for key in ["LOCALAPPDATA", "XDG_DATA_HOME"] {
        assert_eq!(PathBuf::from(env::var_os(key).unwrap()), root.join("user"));
    }
    let spec = AdapterSpec {
        alias: "probe".into(),
        protocol: 1,
        build_id: "v1".into(),
        formats: [AdapterFormat::Csv].into(),
        supports_reset: true,
        supports_trace: false,
        allowed_env: Default::default(),
    };
    let pin = AdapterRegistry::open_user()
        .unwrap()
        .register(spec, &env::current_exe().unwrap(), &[])
        .unwrap()
        .reference;
    let csv = root.join("测试 表.csv");
    fs::write(&csv, "sku\n00123\n").unwrap();
    let seed = root.join("seed");
    fs::write(&seed, b"fixed").unwrap();
    fs::create_dir(root.join("work")).unwrap();
    let inputs = FrozenInputs::freeze(&csv, &seed).unwrap();
    #[cfg(windows)]
    verify_tree(&root, &inputs, &pin, &csv);
    #[cfg(windows)]
    verify_quarantine(&root, &inputs, &pin, &csv);
    assert_eq!(ProcessLimits::default().timeout.as_secs(), 30);
    for mode in ["pre_cancel", "expired", "cooperate"] {
        let w = inputs
            .prepare(&root, mode, Utc::now() + Duration::seconds(30))
            .unwrap();
        if mode == "pre_cancel" {
            assert!(w.request_cancel().unwrap());
            assert!(!w.request_cancel().unwrap());
        }
        let timeout = if mode == "expired" { 0 } else { 650 };
        let limits = ProcessLimits {
            timeout: std::time::Duration::from_millis(timeout),
            ..Default::default()
        };
        let result = run_with_limits(&w, &pin, 42, &Default::default(), limits).unwrap();
        let category = result.failure.unwrap().category;
        println!(
            "{mode} {} {:?} pid={:?} elapsed={} ms",
            result.invocation_id, category, result.pid, result.elapsed_ms
        );
        assert_eq!(
            category,
            if mode == "pre_cancel" {
                ErrorCategory::Cancelled
            } else {
                ErrorCategory::Timeout
            }
        );
        assert!(!result.forced && !result.quarantined);
        if mode == "cooperate" {
            assert!(w.root().join("work/ack").exists());
            assert_eq!(result.exit_code, Some(0));
        } else {
            assert!(result.pid.is_none() && !w.root().join("output/proof").exists());
        }
        assert!(!w.request_cancel().unwrap());
        #[cfg(windows)]
        fs::set_permissions(
            &w.request().input_path,
            csv.metadata().unwrap().permissions(),
        )
        .unwrap();
    }
    for scenario in ["quiet", "flood", "fail", "missing_workdir"] {
        let workspace = inputs
            .prepare(&root, scenario, Utc::now() + Duration::seconds(30))
            .unwrap();
        if scenario == "missing_workdir" {
            fs::remove_dir(&workspace.request().work_dir).unwrap();
        }
        let result = run_adapter(&workspace, &pin, 42, &Default::default()).unwrap();
        let raw = fs::read_to_string(workspace.root().join("process.json")).unwrap();
        assert!(!raw.contains("SECRET-ROW") && !raw.contains("测试 空格"));
        assert!(raw.len() < 4096);
        assert_eq!(serde_json::from_str::<ProcessResult>(&raw).unwrap(), result);
        println!(
            "{scenario} {} exit={:?} ms={} bytes={}/{}",
            result.invocation_id,
            result.exit_code,
            result.elapsed_ms,
            result.stdout.bytes,
            result.stderr.bytes
        );
        if scenario == "missing_workdir" {
            assert_eq!((result.pid, result.exit_code), (None, None));
            let diagnostic = result.failure.unwrap();
            assert_eq!(diagnostic.category, ErrorCategory::ExecutionFailed);
            assert!(diagnostic.message.contains("启动失败"));
            assert!(diagnostic.message.contains(&result.invocation_id));
            assert!(!workspace.root().join("output/proof").exists());
        } else {
            assert_eq!(
                result.invocation_id,
                fs::read_to_string(workspace.root().join("output/proof")).unwrap()
            );
            assert!(result.pid.is_some());
            if scenario == "fail" {
                assert_eq!(result.exit_code, Some(17));
                let diagnostic = result.failure.unwrap();
                assert_eq!(diagnostic.category, ErrorCategory::ExecutionFailed);
                assert!(diagnostic.message.contains(&result.invocation_id));
                assert_eq!(result.stderr.preview, [LineKind::Error]);
            } else {
                assert_eq!(result.exit_code, Some(0));
                assert!(result.failure.is_none());
                for stream in [result.stdout, result.stderr] {
                    if scenario == "flood" {
                        assert_eq!(stream.bytes, 512 * (4096 + 17));
                        assert_eq!(stream.lines, 512);
                        assert!(stream.truncated);
                        assert_eq!(stream.preview[0], LineKind::Info);
                    } else {
                        assert_eq!(stream.bytes, 0);
                    }
                }
            }
        }
        #[cfg(windows)]
        fs::set_permissions(
            &workspace.request().input_path,
            csv.metadata().unwrap().permissions(),
        )
        .unwrap();
    }
}

fn main() {
    let args: Vec<_> = env::args_os().skip(1).collect();
    if args.first().is_some_and(|v| v == "--sleeper") {
        std::thread::sleep(std::time::Duration::from_secs(15));
        return;
    }
    if args.first().is_some_and(|v| v == "--request") {
        assert_eq!(args.len(), 2);
        return probe(Path::new(&args[1]));
    }
    if args.first().is_some_and(|v| v == "--driver") {
        return driver();
    }
    let root = env::temp_dir().join(format!("测试 空格 {}", uuid::Uuid::new_v4()));
    fs::create_dir(&root).unwrap();
    let user = root.join("user");
    let status = Command::new(env::current_exe().unwrap())
        .current_dir(&root)
        .arg("--driver")
        .env("LOCALAPPDATA", &user)
        .env("XDG_DATA_HOME", &user)
        .status()
        .unwrap();
    assert!(status.success(), "{status}");
    fs::remove_dir_all(root).unwrap();
}
