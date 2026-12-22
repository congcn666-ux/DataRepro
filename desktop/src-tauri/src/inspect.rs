use datarepro_infra::inspect_service::{
    run_inspect_with_cancel, InspectFailure, InspectReport, InspectRequest,
};
use serde_json::{json, Value};
use std::{collections::HashMap, path::PathBuf, sync::atomic::AtomicBool};

#[derive(Default)]
pub struct Selection(HashMap<String, PathBuf>);

impl Selection {
    pub fn register(&mut self, path: PathBuf) -> Result<String, String> {
        let file = path.canonicalize().map_err(|_| "无法访问所选文件")?;
        if !file.is_file()
            || !file
                .extension()
                .and_then(|x| x.to_str())
                .is_some_and(|ext| {
                    ext.eq_ignore_ascii_case("csv") || ext.eq_ignore_ascii_case("xlsx")
                })
        {
            return Err("请选择 CSV 或 XLSX 文件".into());
        }
        let id = uuid::Uuid::new_v4().to_string();
        self.0.insert(id.clone(), file);
        Ok(id)
    }

    pub fn path(&self, id: &str) -> Result<PathBuf, String> {
        let path = self.0.get(id).ok_or("未选择此制品")?;
        if path.canonicalize().ok().as_ref() != Some(path) {
            return Err("所选制品已变更，请重新选择".into());
        }
        Ok(path.clone())
    }

    pub fn request_with_delimiter(
        &self,
        id: &str,
        full: bool,
        delimiter: u8,
    ) -> Result<InspectRequest, String> {
        let path = self.path(id)?;
        let csv_options = datarepro_core::tabular::CsvReadOptions {
            delimiter,
            ..Default::default()
        };
        Ok(InspectRequest {
            input_path: path,
            project_dir: None,
            contract_path: None,
            full_scan: full,
            key_columns: Vec::new(),
            save_revision: false,
            profile_id: None,
            profile_name: String::new(),
            edit_reason: String::new(),
            csv_options,
        })
    }
}

pub fn pick_file() -> Result<PathBuf, String> {
    rfd::FileDialog::new()
        .add_filter("表格", &["csv", "xlsx"])
        .pick_file()
        .ok_or_else(|| "未选择文件".into())
}

pub fn inspect(
    request: &InspectRequest,
    cancel: Option<&AtomicBool>,
) -> Result<InspectReport, InspectFailure> {
    run_inspect_with_cancel(request, cancel)
}

pub fn summary(report: &InspectReport) -> Value {
    let preview_rows: Vec<Value> = report
        .profile
        .preview_rows
        .iter()
        .take(20)
        .map(|row| {
            json!({
                "logical_row": row.logical_row,
                "physical_start_row": row.physical_start_row,
                "physical_end_row": row.physical_end_row,
                "kinds": row.cells.iter().map(cell_kind).collect::<Vec<_>>(),
            })
        })
        .collect();
    json!({
        "ok": true,
        "detected_kind": report.detected_kind,
        "input_digest": report.input_digest,
        "scanned_rows": report.scope.scanned_rows(),
        "column_count": report.header.columns.len(),
        "scope": report.scope,
        "sampled": !report.scope.is_full(),
        "columns": report.profile.columns,
        "preview_rows": preview_rows,
        "blockers": report.xlsx_preflight.as_ref().map(|p| p.blockers.clone()).unwrap_or_default(),
    })
}

pub fn failure_summary(fail: &InspectFailure) -> Value {
    let blockers = fail
        .detail
        .as_ref()
        .and_then(|detail| serde_json::from_str::<Value>(detail).ok())
        .filter(|value| value.is_array())
        .unwrap_or_else(|| json!([]));
    json!({
        "ok": false,
        "summary": fail.summary,
        "detail": fail.detail,
        "blockers": blockers,
        "exit_code": fail.exit_code.as_i32(),
    })
}

fn cell_kind(cell: &datarepro_core::tabular::CellRawValue) -> &'static str {
    use datarepro_core::tabular::CellRawValue::*;
    match cell {
        Text { .. } => "text",
        Integer { .. } => "integer",
        Number { .. } => "number",
        Boolean { .. } => "boolean",
        DateTimeSerial { .. } => "datetime",
        Null => "null",
    }
}

#[test]
fn inspect_real_csv_requires_local_selection() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/synthetic/s0/s0_left.csv");
    let mut selection = Selection::default();
    assert!(selection
        .request_with_delimiter(path.to_str().unwrap(), true, b',')
        .is_err());
    assert!(selection
        .register(path.with_file_name("s0_expected.json"))
        .is_err());
    let id = selection.register(path).unwrap();
    let req = selection.request_with_delimiter(&id, true, b',').unwrap();
    let report = inspect(&req, None).unwrap();
    assert_eq!(report.scope.scanned_rows(), 10);
    assert_eq!(report.header.columns.len(), 6);
    assert!(Selection::default()
        .request_with_delimiter(&id, false, b',')
        .is_err());
}

#[test]
fn preview_hides_row_201_anomaly_until_full_scan() {
    let path = std::env::temp_dir().join(format!("datarepro-d6-05-{}.csv", uuid::Uuid::new_v4()));
    let mut csv = String::from("sku,order_date,amount\n");
    for i in 1..=200 {
        csv.push_str(&format!("{},2026-12-01,10.00\n", 1000 + i));
    }
    csv.push_str("00123,03/04/2026,25.50\n");
    std::fs::write(&path, csv).unwrap();
    let mut selection = Selection::default();
    let id = selection.register(path.clone()).unwrap();
    let preview = inspect(
        &selection.request_with_delimiter(&id, false, b',').unwrap(),
        None,
    )
    .unwrap();
    assert!(!preview.scope.is_full());
    assert_eq!(preview.scope.scanned_rows(), 200);
    assert!(!preview.profile.columns[0].has_mixed_types);
    let preview_summary = summary(&preview);
    assert_eq!(preview_summary["sampled"], true);
    assert_eq!(preview_summary["preview_rows"][0]["logical_row"], 1);
    let full = inspect(
        &selection.request_with_delimiter(&id, true, b',').unwrap(),
        None,
    )
    .unwrap();
    assert!(full.scope.is_full());
    assert_eq!(full.scope.scanned_rows(), 201);
    assert!(full.profile.columns[0].has_mixed_types);
    assert_eq!(full.profile.columns[0].first_mixed_row, Some(201));
    let full_summary = summary(&full);
    assert_eq!(full_summary["sampled"], false);
    assert_eq!(full_summary["columns"][0]["first_mixed_row"], 201);
    let _ = std::fs::remove_file(path);
}
