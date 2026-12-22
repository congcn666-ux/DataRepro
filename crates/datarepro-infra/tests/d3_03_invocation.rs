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
                let mut perms = input.metadata().unwrap().permissions();
                perms.set_readonly(false);
                fs::set_permissions(input, perms).unwrap();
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
