//! D2-12：在无外部适配器的独立工作目录中验收离线工具。
use datarepro_infra::diff_store::{DiffQueryFilter, DiffStore};
use datarepro_infra::history_store::{query_run_history, HistoryQueryFilter};
use datarepro_infra::project_store::ProjectStore;
use serde_json::{json, Value};
use std::{
    fs,
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
    time::SystemTime,
};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct Offline(PathBuf);

impl Offline {
    fn new() -> Self {
        let nonce = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("d2-12-{}-{nonce}-{seq}", std::process::id()));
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

fn simple_project(left: &str, right: &str) -> Offline {
    let w = Offline::new();
    let fields = json!({"sku":"sku","name":"name"});
    let rules = json!({"protocol":1,"left_mapping":fields,"right_mapping":fields,
        "business_keys":["sku"],"fields":[{"canonical_name":"sku","field_type":"text"},
        {"canonical_name":"name","field_type":"text"}]});
    fs::write(w.0.join("rules.json"), rules.to_string()).unwrap();
    for (file, rows) in [("left.csv", left), ("right.csv", right)] {
        fs::write(w.0.join(file), format!("sku,name\n{rows}")).unwrap();
        w.run(&["inspect", "--input", file, "--full"], 0);
    }
    w
}

#[test]
fn e04_duplicate_rows_stay_together_across_pages() {
    let w = simple_project("00123,SECRET-一\n00123,SECRET-二\n", "00123,SECRET-三\n");
    let m = w.compare(4);
    assert_eq!(m["outcome"], "inconclusive");
    let s: datarepro_core::diff::DiffSummary =
        serde_json::from_value(m["summary"].clone()).unwrap();
    s.verify_row_conservation().unwrap();
    assert_eq!((s.left_total_rows, s.right_total_rows), (2, 1));
    assert_eq!(
        (
            s.ambiguous_groups,
            s.ambiguous_left_rows,
            s.ambiguous_right_rows
        ),
        (1, 2, 1)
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
    assert_eq!(page.total_matched, 1);
    assert_eq!(page.items[0].left_ordinals.len(), 2);
    assert_eq!(page.items[0].right_ordinals.len(), 1);
    assert!(!page.has_more);
    let model = w.report(&m, "e04");
    assert_eq!(model["preview_items"].as_array().unwrap().len(), 1);

    // 另一个不带前导零的键必须单独比较，不能并入歧义组。
    let mixed = simple_project(
        "00123,SECRET-一\n00123,SECRET-二\n123,SECRET-old\n",
        "00123,SECRET-三\n123,SECRET-new\n",
    );
    // docs/04 第五节：歧义导致整次不完整，保留已确定的修改。
    let result = mixed.compare(4);
    assert_eq!(result["outcome"], "inconclusive");
    assert_eq!(result["summary"]["modified_keys"], 1);
    assert_eq!(result["summary"]["ambiguous_groups"], 1);
    let store = mixed.diffs(&result);
    let id = result["run_id"].as_str().unwrap();
    let filter = DiffQueryFilter::default();
    let first = store.query_diffs(id, &filter, None, Some(1)).unwrap();
    assert!(first.has_more && first.next_cursor.is_some());
    let second = store
        .query_diffs(id, &filter, first.next_cursor.as_deref(), Some(1))
        .unwrap();
    assert_eq!((first.total_matched, second.total_matched), (2, 2));
    assert!(!second.has_more && second.next_cursor.is_none());
    assert_ne!(first.items[0].diff_id, second.items[0].diff_id);
    assert_ne!(first.items[0].key_token, second.items[0].key_token);
    let model = mixed.report(&result, "mixed");
    assert_eq!(model["truncation"]["shown_diff_items"], 2);
}

#[test]
fn valid_empty_and_damaged_snapshot_have_distinct_results() {
    let w = simple_project("SECRET-key,SECRET-value\n", "");
    let valid = w.compare(1);
    assert_eq!(valid["outcome"], "unapproved_differences");
    assert_eq!(valid["summary"]["right_total_rows"], 0);
    assert_eq!(valid["summary"]["missing_keys"], 1);
    let id = valid["run_id"].as_str().unwrap();
    let page = w
        .diffs(&valid)
        .query_diffs(id, &DiffQueryFilter::default(), None, Some(1))
        .unwrap();
    assert_eq!(page.total_matched, 1);
    assert_eq!(page.items[0].left_ordinals.len(), 1);
    assert!(page.items[0].right_ordinals.is_empty());
    let report = w.report(&valid, "empty");
    assert_eq!(report["truncation"]["shown_diff_items"], 1);
    if std::env::var_os("DATAREPRO_SAVE_D2_REPORT").is_some() {
        let target = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(id);
        fs::create_dir(&target).unwrap();
        for name in ["empty.html", "empty.json"] {
            fs::copy(w.0.join("reports").join(name), target.join(name)).unwrap();
        }
        eprintln!("遮盖报告 {}", target.display());
    }

    fs::write(w.0.join("right.csv"), b"").unwrap();
    let failed = w.compare(3);
    assert_eq!(failed["status"], "failed");
    assert_eq!(failed["diagnostics"][0]["side"], "right");
    assert!(failed["summary"].is_null() && failed["diffs_db_relative_path"].is_null());
    let run_dir =
        w.0.join("project/runs")
            .join(failed["run_id"].as_str().unwrap());
    assert!(!run_dir.join("diffs.sqlite").exists());
    let failure_report = w.report(&failed, "damaged");
    assert_eq!(failure_report["truncation"]["total_diff_items"], 0);
    assert!(failure_report["summary"].is_null());
}
