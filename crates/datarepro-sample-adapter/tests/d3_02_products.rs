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

fn fixture(name: &str) -> String {
    fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/synthetic/s1")
            .join(name),
    )
    .unwrap()
}

fn check_expected(rows: &[RecordLine], name: &str) {
    use datarepro_core::contract::TypedValue::*;
    let expected = fixture(name);
    assert_eq!(expected.lines().count(), rows.len() + 1);
    for (i, (item, line)) in rows.iter().zip(expected.lines().skip(1)).enumerate() {
        let c: Vec<_> = line.split(',').collect();
        assert_eq!(c.len(), 6);
        assert_eq!(item.ordinal, i as u64 + 1);
        assert_eq!(item.fields.len(), 6);
        assert_eq!(item.fields["sku"], Text(c[0].into()));
        assert_eq!(item.fields["product_name"], Text(c[1].into()));
        assert_eq!(item.fields["qty"], Integer(c[2].parse().unwrap()));
        assert_eq!(item.fields["unit_price"], Decimal(c[3].into()));
        assert_eq!(item.fields["amount"], Decimal(c[4].into()));
        assert_eq!(item.fields["updated_at"], DateTime(c[5].into()));
    }
}

#[test]
fn s1_full_rows_and_trace_in_both_orders() {
    let oracle: serde_json::Value = serde_json::from_str(&fixture("s1_expected.json")).unwrap();
    for (file, prefix, modified) in [
        ("s1_input.csv", "s1", true),
        ("s1_input_reversed_conflict.csv", "s1_rev", false),
    ] {
        let input = fixture(file);
        let left = Trial::new(&input).records(A);
        let right = Trial::new(&input).records(B);
        assert_eq!((left.len(), right.len()), (1000, 999));
        check_expected(&left, &format!("{prefix}_output_a.csv"));
        check_expected(&right, &format!("{prefix}_output_b.csv"));
        let mut baseline = std::collections::BTreeMap::new();
        for item in &left {
            let sku = &item.fields["sku"];
            let datarepro_core::contract::TypedValue::Text(key) = sku else {
                panic!("要求文本键")
            };
            assert!(baseline.insert(key.clone(), item).is_none());
            assert_eq!(item.source_refs.len(), 1);
            assert_eq!(item.source_refs[0].origin_row, Some(item.ordinal));
        }
        let mut same = 0;
        for item in &right {
            let datarepro_core::contract::TypedValue::Text(key) = &item.fields["sku"] else {
                panic!("要求文本键")
            };
            let original = baseline.remove(key).unwrap();
            if key == "123" {
                let refs: Vec<_> = item
                    .source_refs
                    .iter()
                    .map(|s| {
                        (
                            s.logical_row,
                            s.origin_row,
                            s.physical_start_row,
                            s.physical_end_row,
                        )
                    })
                    .collect();
                assert_eq!(refs, [(44, Some(44), 45, 45), (799, Some(799), 800, 800)]);
            }
            let changed: Vec<_> = item
                .fields
                .keys()
                .filter(|k| *k != "updated_at" && item.fields[*k] != original.fields[*k])
                .collect();
            if changed.is_empty() {
                same += 1;
            } else {
                assert!(modified && key == "123");
                let fields = oracle["expected_modified_keys"][0]["changed_fields"]
                    .as_object()
                    .unwrap();
                assert_eq!(changed.len(), fields.len());
                for field in changed {
                    let value = |r: &RecordLine| {
                        serde_json::to_value(&r.fields[field]).unwrap()["value"]
                            .to_string()
                            .trim_matches('"')
                            .to_owned()
                    };
                    assert_eq!(value(original), fields[field]["a"]);
                    assert_eq!(value(item), fields[field]["b"]);
                }
            }
        }
        assert_eq!(same, if modified { 998 } else { 999 });
        assert_eq!(baseline.into_keys().collect::<Vec<_>>(), ["00123"]);
    }
}

#[test]
fn no_leading_zero_versions_agree_with_multiline_source() {
    let csv=format!("{HEADER}123,\"Tea,\nGreen\",2,1.20,2.40,2026-01-02T00:00:00Z\nP0001,Cup,1,3.00,3.00,2026-01-03T00:00:00Z\n");
    let left = Trial::new(&csv).records(A);
    let right = Trial::new(&csv).records(B);
    assert_eq!(left, right);
    assert_eq!(left.len(), 2);
    let span = &left[0].source_refs[0];
    assert_eq!((span.physical_start_row, span.physical_end_row), (2, 3));
    assert_eq!(left[1].source_refs[0].physical_start_row, 4);
}
