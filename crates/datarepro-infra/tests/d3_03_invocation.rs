use chrono::{Duration, Utc};
use datarepro_core::contract::parse_and_validate_request;
use datarepro_infra::hash::sha256_file_prefixed;
use datarepro_infra::invocation::{FrozenInputs, InvocationError};
use std::{
    fs,
    path::{Path, PathBuf},
};

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("调用 隔离 {}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join("work")).unwrap();
        fs::write(root.join("原表.csv"), "sku\n00123\n").unwrap();
        fs::write(root.join("seed"), b"fixed").unwrap();
        Self(root)
    }
    fn freeze(&self) -> FrozenInputs {
        FrozenInputs::freeze(&self.0.join("原表.csv"), &self.0.join("seed")).unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        #[cfg(windows)]
        for dir in fs::read_dir(self.0.join("work")).unwrap().flatten() {
            let input = dir.path().join("input.csv");
            if input.is_file() {
                let original = self.0.join("原表.csv").metadata().unwrap().permissions();
                fs::set_permissions(input, original).unwrap();
            }
        }
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn f06_t01_mutating_a_does_not_change_b() {
    let f = Fixture::new();
    let inputs = f.freeze();
    let digest = sha256_file_prefixed(&f.0.join("seed")).unwrap();
    let prepare = || {
        inputs
            .prepare(&f.0, "profile-1", Utc::now() + Duration::seconds(30))
            .unwrap()
    };
    let a = prepare();
    fs::write(&a.request().seed_ref, b"changed").unwrap();
    let markers = [
        "work/products.sqlite",
        "output/manifest.json",
        "tmp/cache",
        "inbox/message",
    ];
    for marker in markers {
        fs::write(a.root().join(marker), b"private").unwrap();
    }
    let b = prepare();
    assert_ne!(a.request().invocation_id, b.request().invocation_id);
    assert_ne!(a.request().input_path, b.request().input_path);
    assert_ne!(a.request().seed_ref, b.request().seed_ref);
    for w in [&a, &b] {
        let req =
            parse_and_validate_request(&fs::read_to_string(w.request_path()).unwrap()).unwrap();
        assert_eq!(&req, w.request());
        assert_eq!(w.seed_digest(), digest);
        assert!(Path::new(&req.input_path)
            .metadata()
            .unwrap()
            .permissions()
            .readonly());
        assert_eq!(
            sha256_file_prefixed(Path::new(&req.input_path)).unwrap(),
            inputs.input_digest()
        );
        println!("{} prepared {}", req.invocation_id, w.seed_digest());
    }
    assert_eq!(fs::read(&b.request().seed_ref).unwrap(), b"fixed");
    assert_eq!(fs::read(f.0.join("seed")).unwrap(), b"fixed");
    for marker in markers {
        assert!(!b.root().join(marker).exists());
    }
}

#[test]
fn source_drift_aborts_before_handoff() {
    for file in ["原表.csv", "seed"] {
        let f = Fixture::new();
        let inputs = f.freeze();
        fs::write(f.0.join(file), b"drift").unwrap();
        assert!(matches!(
            inputs.prepare(&f.0, "p", Utc::now() + Duration::seconds(30)),
            Err(InvocationError::Changed(_))
        ));
        assert_eq!(fs::read_dir(f.0.join("work")).unwrap().count(), 0);
    }
}

// 由父测试在独立进程中设置模拟凭据，不修改并发测试的全局环境。
#[test]
fn child_environment_is_explicit_and_private() {
    use datarepro_infra::adapter_registry::{AdapterFormat, AdapterRegistry, AdapterSpec};
    use std::{collections::BTreeMap, env, process::Command};
    const TEST: &str = "child_environment_is_explicit_and_private";
    let exe = env::current_exe().unwrap();
    if env::var("TEST_OPTION").as_deref() == Ok("explicit-test-only") {
        assert!(env::var_os("DATABASE_URL").is_none());
        assert!(env::var_os("D3_03_DRIVER").is_none());
        assert_eq!(env::var("TZ").unwrap(), "UTC");
        assert_eq!(env::var("LC_ALL").unwrap(), "C");
        assert_eq!(env::var("DATAREPRO_RANDOM_SEED").unwrap(), "42");
        let cwd = env::current_dir().unwrap().canonicalize().unwrap();
        assert_eq!(cwd.file_name().unwrap(), "work");
        let root = cwd.parent().unwrap();
        for key in ["TMP", "TEMP", "TMPDIR"] {
            assert_eq!(PathBuf::from(env::var_os(key).unwrap()), root.join("tmp"));
        }
        let inbox = PathBuf::from(env::var_os("DATAREPRO_TEST_INBOX").unwrap());
        assert_eq!(inbox, root.join("inbox"));
        assert!(!inbox.join("proof").exists());
        assert_eq!(fs::read(root.join("seed.dat")).unwrap(), b"fixed");
        fs::write(root.join("seed.dat"), b"changed").unwrap();
        fs::write(inbox.join("proof"), b"ok").unwrap();
    } else if env::var("D3_03_DRIVER").as_deref() == Ok("fixture") {
        let f = Fixture::new();
        // 登记仅发生在显式隔离的测试目录中。
        let sandbox = env::current_dir().unwrap().join("user");
        for key in ["LOCALAPPDATA", "XDG_DATA_HOME"] {
            assert_eq!(PathBuf::from(env::var_os(key).unwrap()), sandbox);
        }
        let spec = AdapterSpec {
            alias: "probe".into(),
            protocol: 1,
            build_id: "v1".into(),
            formats: [AdapterFormat::Csv].into(),
            supports_reset: true,
            supports_trace: false,
            allowed_env: ["TEST_OPTION".into(), "DATABASE_URL".into(), "tZ".into()].into(),
        };
        let pin = AdapterRegistry::open_user()
            .unwrap()
            .register(spec, &exe, &[])
            .unwrap()
            .reference;
        let inputs = f.freeze();
        for side in ["A", "B"] {
            let w = inputs
                .prepare(&f.0, "p", Utc::now() + Duration::seconds(30))
                .unwrap();
            for name in ["OTHER", "tZ"] {
                assert!(matches!(
                    w.prepare_command(&pin, 42, &BTreeMap::from([(name.into(), "x".into())])),
                    Err(InvocationError::Invalid(_))
                ));
            }
            let settings = BTreeMap::from([("TEST_OPTION".into(), "explicit-test-only".into())]);
            let mut cmd = w.prepare_command(&pin, 42, &settings).unwrap();
            let child = cmd.args(["--exact", TEST, "--nocapture"]).output().unwrap();
            assert!(child.status.success(), "{child:?}");
            assert_eq!(fs::read(w.root().join("inbox/proof")).unwrap(), b"ok");
            assert_eq!(fs::read(&w.request().seed_ref).unwrap(), b"changed");
            println!(
                "{} {} prepared -> exited 0",
                side,
                w.request().invocation_id
            );
            let raw = fs::read_to_string(w.root().join("initial.json")).unwrap();
            assert!(!raw.contains("explicit-test-only") && !raw.contains("canary-business"));
            let saved: serde_json::Value = serde_json::from_str(&raw).unwrap();
            assert_eq!(saved["seed_digest"], w.seed_digest());
            assert_eq!(saved["random_seed"], 42);
            assert_eq!(saved["provided_names"], serde_json::json!(["TEST_OPTION"]));
            assert!(w.prepare_command(&pin, 42, &settings).is_err());
        }
    } else {
        assert!(
            env::var_os("DATAREPRO_TEST_INBOX").is_none(),
            "未收到探针参数"
        );
        let f = Fixture::new();
        let user = f.0.join("user");
        let driver = Command::new(exe)
            .current_dir(&f.0)
            .args(["--exact", TEST, "--nocapture"])
            .env("LOCALAPPDATA", &user)
            .env("XDG_DATA_HOME", &user)
            .env("D3_03_DRIVER", "fixture")
            .env("DATABASE_URL", "canary-business")
            .output()
            .unwrap();
        assert!(driver.status.success(), "{driver:?}");
        let stdout = String::from_utf8_lossy(&driver.stdout);
        assert_eq!(stdout.matches("prepared -> exited 0").count(), 2);
        println!("{stdout}");
    }
}
