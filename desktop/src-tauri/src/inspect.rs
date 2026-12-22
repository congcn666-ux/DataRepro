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

    pub fn request(&self, id: &str, full: bool) -> Result<InspectRequest, String> {
        let path = self.path(id)?;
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
            csv_options: Default::default(),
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
    json!({
        "detected_kind": report.detected_kind,
        "input_digest": report.input_digest,
        "scanned_rows": report.scope.scanned_rows(),
        "column_count": report.header.columns.len(),
        "scope": report.scope,
    })
}

#[test]
fn inspect_real_csv_requires_local_selection() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/synthetic/s0/s0_left.csv");
    let mut selection = Selection::default();
    assert!(selection.request(path.to_str().unwrap(), true).is_err());
    assert!(selection
        .register(path.with_file_name("s0_expected.json"))
        .is_err());
    let id = selection.register(path).unwrap();
    let req = selection.request(&id, true).unwrap();
    let report = inspect(&req, None).unwrap();
    assert_eq!(report.scope.scanned_rows(), 10);
    assert_eq!(report.header.columns.len(), 6);
    assert!(Selection::default().request(&id, false).is_err());
}
