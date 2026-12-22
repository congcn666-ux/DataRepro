use datarepro_core::contract::{
    manifest_is_acceptable_for_compare, parse_and_validate_manifest,
    parse_and_validate_record_line, RecordLine,
};
use datarepro_infra::hash::sha256_file_prefixed;
use serde_json::json;
use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
    time::SystemTime,
};

const A: &str = env!("CARGO_BIN_EXE_datarepro-sample-adapter-a");
const B: &str = env!("CARGO_BIN_EXE_datarepro-sample-adapter-b");
const HEADER: &str = "sku,product_name,qty,unit_price,amount,updated_at\n";

struct Trial(PathBuf);

impl Trial {
    fn new(input: &str) -> Self {
        let nonce = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("product demo {} {nonce}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("seed.dat"), b"fixed seed").unwrap();
        fs::write(dir.join("input.csv"), input).unwrap();
        let request = json!({"protocol":1,"invocation_id":"test-product","input_path":dir.join("input.csv"),
            "work_dir":dir.join("work"),"seed_ref":dir.join("seed.dat"),"output_dir":dir.join("out"),
            "deadline_utc":"2099-01-01T00:00:00Z","profile_ref":"s1"});
        fs::write(dir.join("request.json"), request.to_string()).unwrap();
        Self(dir)
    }

    fn invoke(&self, bin: &str, args: &[&str]) -> Output {
        Command::new(bin)
            .current_dir(&self.0)
            .env("PATH", "")
            .args(["--request", "request.json"])
            .args(args)
            .output()
            .unwrap()
    }

    fn records(&self, bin: &str) -> Vec<RecordLine> {
        let output = self.invoke(bin, &[]);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let out = self.0.join("out");
        let manifest =
            parse_and_validate_manifest(&fs::read_to_string(out.join("manifest.json")).unwrap())
                .unwrap();
        manifest_is_acceptable_for_compare(&manifest).unwrap();
        assert_eq!(manifest.invocation_id.as_deref(), Some("test-product"));
        let expected_build = format!(
            "{}@{}",
            std::path::Path::new(bin)
                .file_stem()
                .unwrap()
                .to_str()
                .unwrap(),
            env!("CARGO_PKG_VERSION")
        );
        assert_eq!(manifest.build_id.unwrap(), expected_build);
        let file = out.join("records.jsonl");
        assert_eq!(
            manifest.records_digest,
            sha256_file_prefixed(&file).unwrap()
        );
        let rows: Vec<_> = fs::read_to_string(file)
            .unwrap()
            .lines()
            .map(|s| parse_and_validate_record_line(s).unwrap())
            .collect();
        assert_eq!(manifest.row_count, rows.len() as u64);
        rows
    }
}

impl Drop for Trial {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }
}

#[test]
fn fixed_binaries_reject_switches_and_commit_header_only_input() {
    for bin in [A, B] {
        let w = Trial::new(HEADER);
        assert!(!w.invoke(bin, &["--variant", "a"]).status.success());
        assert!(!w.0.join("out/manifest.json").exists());
        assert!(w.records(bin).is_empty());
    }
}

#[test]
fn failed_import_rolls_back_without_publishing() {
    let w=Trial::new(&format!("{HEADER}ok,Tea,1,2.00,2.00,2026-01-01T00:00:00Z\nbad,Milk,2,invalid,4.00,2026-01-01T00:00:00Z\n"));
    assert!(!w.invoke(A, &[]).status.success());
    for file in [
        "out/manifest.json",
        "out/records.jsonl",
        "work/committed_state.json",
    ] {
        assert!(!w.0.join(file).exists());
    }
    let db = rusqlite::Connection::open_with_flags(
        w.0.join("work/products.sqlite"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let rows: i64 = db
        .query_row(
            "SELECT (SELECT COUNT(*) FROM products)+(SELECT COUNT(*) FROM sources)",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(rows, 0);
}
