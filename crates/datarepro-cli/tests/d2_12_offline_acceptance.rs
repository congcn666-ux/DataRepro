//! D2-12：在无外部适配器的独立工作目录中验收离线工具。
use datarepro_infra::diff_store::{DiffQueryFilter, DiffStore};
use datarepro_infra::history_store::{query_run_history, HistoryQueryFilter};
use datarepro_infra::project_store::ProjectStore;
use serde_json::{json, Value};
use std::{fs, path::PathBuf, process::Command, time::SystemTime};

struct Offline(PathBuf);

impl Offline {
    fn new() -> Self {
        let nonce = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("d2-12-{}-{nonce}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let work = Self(dir);
        work.run(
            &["project", "init", "--dir", "project", "--name", "offline"],
            0,
        );
        work
    }

    fn run(&self, args: &[&str], code: i32) -> Value {
        let out = Command::new(env!("CARGO_BIN_EXE_datarepro"))
            .current_dir(&self.0)
            .env("PATH", "")
            .args(args)
            .arg("--json")
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(code), "{args:?} {out:?}");
        let body: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(body["exit_code"], code);
        body
    }

    fn compare(&self, code: i32) -> Value {
        self.run(
            &[
                "compare",
                "--project",
                "project",
                "--left",
                "left.csv",
                "--right",
                "right.csv",
                "--contract",
                "rules.json",
            ],
            code,
        )["data"]["manifest"]
            .clone()
    }

    fn report(&self, manifest: &Value, name: &str) -> Value {
        let id = manifest["run_id"].as_str().unwrap();
        self.run(
            &[
                "report",
                "--project",
                "project",
                "--run-id",
                id,
                "--out-dir",
                "reports",
                "--name",
                name,
            ],
            0,
        );
        for ext in ["html", "json"] {
            let content = fs::read_to_string(self.0.join(format!("reports/{name}.{ext}"))).unwrap();
            for secret in [
                "SKU-0001",
                "CatalogItem-01",
                "SECRET-",
                self.0.to_str().unwrap(),
            ] {
                assert!(!content.contains(secret), "原始信息出现在 {ext}");
            }
        }
        let model: Value =
            serde_json::from_slice(&fs::read(self.0.join(format!("reports/{name}.json"))).unwrap())
                .unwrap();
        assert_eq!(model["masking_applied"], true);
        assert_eq!(model["reduction_capability"]["allowed"], false);
        assert_eq!(model["summary"], manifest["summary"]);
        model
    }

    fn diffs(&self, m: &Value) -> DiffStore {
        DiffStore::open(
            self.0
                .join("project")
                .join(m["diffs_db_relative_path"].as_str().unwrap()),
        )
        .unwrap()
    }
}

impl Drop for Offline {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            fs::remove_dir_all(&self.0).unwrap();
        } else {
            eprintln!("保留失败现场 {:?}", self.0);
        }
    }
}

#[test]
fn e02_reordered_snapshots_without_adapter() {
    let w = Offline::new();
    let source =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/synthetic/s0");
    let expected: Value =
        serde_json::from_slice(&fs::read(source.join("s0_expected.json")).unwrap()).unwrap();
    for (src, dst) in [
        ("s0_left.csv", "left.csv"),
        ("s0_right_reordered.csv", "right.csv"),
    ] {
        fs::copy(source.join(src), w.0.join(dst)).unwrap();
        w.run(&["inspect", "--input", dst, "--full"], 0);
    }
    let mapping = &expected["field_mapping"];
    let rules = json!({
        "protocol":1, "left_mapping":mapping["left"], "right_mapping":mapping["right"],
        "fields":[{"canonical_name":"sku","field_type":"text"},
                  {"canonical_name":"product_name","field_type":"text"},
                  {"canonical_name":"qty","field_type":"integer"},
                  {"canonical_name":"unit_price","field_type":"decimal","decimal":{"scale":2}},
                  {"canonical_name":"amount","field_type":"decimal","decimal":{"scale":2}},
                  {"canonical_name":"updated_at","field_type":"text"}],
        "business_keys":expected["business_key"],
        "ignored_fields":[{"field":"updated_at","reason":"同步时间独立生成"}]
    });
    fs::write(w.0.join("rules.json"), rules.to_string()).unwrap();
    let m = w.compare(0);
    assert_eq!(m["outcome"], "identical");
    assert_eq!(m["summary"]["identical_keys"], 10);
    assert_eq!(m["total_diff_items"], 0);
    assert_eq!(m["reduction_allowed"], false);
    let model = w.report(&m, "s0");
    assert_eq!(
        model["declared_scope"]["ignored_fields"],
        expected["ignored_fields"]
    );
    let page = w
        .diffs(&m)
        .query_diffs(
            m["run_id"].as_str().unwrap(),
            &DiffQueryFilter::default(),
            None,
            Some(1),
        )
        .unwrap();
    assert_eq!(page.total_matched, 0);
    assert!(page.items.is_empty() && !page.has_more);
    w.run(
        &[
            "compare",
            "--project",
            "project",
            "--left",
            "left.csv",
            "--right",
            "right.csv",
            "--contract",
            "rules.json",
            "--reduce",
        ],
        2,
    );
    let (store, _) = ProjectStore::open(w.0.join("project")).unwrap();
    let history = query_run_history(&store, &HistoryQueryFilter::default()).unwrap();
    assert_eq!(history.len(), 1);
    assert!(
        history[0].missing_artifacts.is_empty(),
        "{:?}",
        history[0].missing_artifacts
    );
    assert!(!history[0].can_replay);
    let id = m["run_id"].as_str().unwrap();
    w.run(
        &[
            "report",
            "--project",
            "project",
            "--run-id",
            id,
            "--out-dir",
            "project/exports",
            "--name",
            "internal",
        ],
        0,
    );
    let internal = w.0.join("project/exports/internal.json");
    fs::remove_file(&internal).unwrap();
    let after = query_run_history(&store, &HistoryQueryFilter::default()).unwrap();
    assert_eq!(after[0].missing_artifacts, ["exports/internal.json"]);
}
