use crate::bridge::Bridge;
use datarepro_core::report::{ReportBuildOptions, ReportSummaryModel};
use datarepro_infra::compare_service::CompareManifest;
use datarepro_infra::hash::sha256_file_prefixed;
use datarepro_infra::history_store::{query_run_history, HistoryQueryFilter};
use datarepro_infra::input_intake::OsSpaceChecker;
use datarepro_infra::report_builder::build_report_summary_for_run;
use datarepro_infra::report_export::{export_run_report, ReportExportFormat};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{collections::HashMap, fs, path::PathBuf};

#[derive(Clone)]
pub struct ExportedReportEntry {
    pub report_id: String,
    pub run_id: String,
    pub dir_label: String,
    pub file_stem: String,
    pub json_path: Option<PathBuf>,
    pub html_path: Option<PathBuf>,
    pub includes_raw_values: bool,
    pub masking_applied: bool,
    pub generated_at: String,
}

#[derive(Default)]
pub struct ReportCenterState {
    pub exported: HashMap<String, ExportedReportEntry>,
    pub order: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LoadReportParams {
    #[serde(default)]
    run_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExportReportParams {
    run_id: String,
    #[serde(default)]
    dir_id: Option<String>,
    #[serde(default)]
    slot: Option<String>,
    #[serde(default)]
    file_stem: Option<String>,
    #[serde(default)]
    format: Option<String>,
    #[serde(default)]
    include_raw_values: bool,
    #[serde(default)]
    confirm_sensitive: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OpenReportParams {
    report_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SimulateMissingParams {
    run_id: String,
    target: String,
}

pub fn handle(bridge: &mut Bridge, operation: &str, params: &Value) -> Result<Value, String> {
    match operation {
        "load_report_center" => load_report_center(bridge, params),
        "export_report" => export_report(bridge, params),
        "open_local_report_summary" => open_local_report_summary(bridge, params),
        "simulate_missing_artifact" => simulate_missing_artifact(bridge, params),
        _ => Err("未登记的桌面操作".into()),
    }
}

fn reject_paths(params: &Value, message: &str) -> Result<(), String> {
    let obj = params.as_object().ok_or(message)?;
    if obj.keys().any(|key| {
        matches!(
            key.as_str(),
            "path" | "dir" | "out_dir" | "file" | "output" | "target_path"
        )
    }) {
        return Err(message.into());
    }
    Ok(())
}

fn validate_identifier(value: &str, label: &str) -> Result<(), String> {
    if value.is_empty()
        || value.len() > 80
        || !value
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
    {
        return Err(format!("无效的{label}"));
    }
    Ok(())
}

fn load_report_center(bridge: &mut Bridge, params: &Value) -> Result<Value, String> {
    reject_paths(params, "读取历史报告不接受路径参数")?;
    let req: LoadReportParams =
        serde_json::from_value(params.clone()).map_err(|_| "无效历史报告查询参数")?;
    let store = bridge.session.opened()?;
    let project_dir = store.root().to_path_buf();

    let history = query_run_history(
        store,
        &HistoryQueryFilter {
            include_archived: true,
            ..HistoryQueryFilter::default()
        },
    )
    .map_err(|e| e.to_string())?;

    let mut runs = Vec::new();
    for entry in &history {
        let manifest_path = project_dir
            .join("runs")
            .join(&entry.run_id)
            .join("compare_manifest.json");
        if !manifest_path.is_file() {
            continue;
        }
        let manifest: CompareManifest =
            serde_json::from_slice(&fs::read(&manifest_path).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?;
        let missing = inspect_missing_artifacts(&project_dir, &manifest, &entry.missing_inputs);
        let replayable = missing.is_empty() && manifest.reduction_allowed;
        runs.push(json!({
            "run_id": entry.run_id,
            "mode": manifest.mode,
            "status": entry.status,
            "outcome": entry.outcome,
            "baseline_label": entry.baseline_label,
            "candidate_label": entry.candidate_label,
            "total_diff_items": manifest.total_diff_items,
            "missing_count": missing.len(),
            "replayable": replayable,
            "replay_label": if !missing.is_empty() {
                "制品缺失，不可复跑"
            } else if manifest.reduction_allowed {
                "制品完整，可复跑"
            } else {
                "快照模式，不可自动重放"
            },
        }));
    }

    let selected_run_id = req
        .run_id
        .or_else(|| bridge.session.run.last_run.clone())
        .or_else(|| {
            runs.first()
                .and_then(|item| item["run_id"].as_str())
                .map(str::to_string)
        });

    let detail = if let Some(ref run_id) = selected_run_id {
        validate_identifier(run_id, "运行标识")?;
        let manifest_path = project_dir
            .join("runs")
            .join(run_id)
            .join("compare_manifest.json");
        if manifest_path.is_file() {
            let manifest: CompareManifest =
                serde_json::from_slice(&fs::read(&manifest_path).map_err(|e| e.to_string())?)
                    .map_err(|e| e.to_string())?;
            let missing_inputs = history
                .iter()
                .find(|h| &h.run_id == run_id)
                .map(|h| h.missing_inputs.clone())
                .unwrap_or_default();
            let missing_artifacts =
                inspect_missing_artifacts(&project_dir, &manifest, &missing_inputs);
            let summary =
                build_report_summary_for_run(store, run_id, &ReportBuildOptions::default())
                    .map_err(|e| e.to_string())?;
            let replayable = missing_artifacts.is_empty() && manifest.reduction_allowed;
            Some(json!({
                "run_id": run_id,
                "mode": summary.run.mode,
                "status": summary.run.status,
                "outcome": summary.run.outcome,
                "total_diff_items": summary.truncation.total_diff_items,
                "shown_diff_items": summary.truncation.shown_diff_items,
                "truncated": summary.truncation.truncated,
                "unexecuted_steps": summary.unexecuted_steps,
                "limitations": summary.limitations,
                "missing_artifacts": missing_artifacts,
                "has_missing_artifacts": !missing_artifacts.is_empty(),
                "replayable": replayable,
                "replay_label": if !missing_artifacts.is_empty() {
                    "制品缺失，不可复跑（仅可查看摘要）"
                } else if manifest.reduction_allowed {
                    "制品完整，可复跑"
                } else {
                    "离线快照模式，不可自动重放"
                },
                "masked_items": [
                    "敏感业务键（使用报告内临时编号 key_0001 等）",
                    "字段原值（默认以 [MASKED] 遮盖）",
                    "本机绝对路径与原始外部日志",
                    "原始输入附件与精简样本（默认不随报告导出）"
                ],
                "sensitive_attachment_warning": "默认导出仅包含脱敏后的离线 HTML 与 JSON 摘要，不含原附件与原值；若需包含字段原值须单独显式确认。",
                "preview_items": summary.preview_items,
            }))
        } else {
            None
        }
    } else {
        None
    };

    let exported: Vec<Value> = bridge
        .reports
        .order
        .iter()
        .filter_map(|id| bridge.reports.exported.get(id))
        .map(|item| {
            json!({
                "report_id": item.report_id,
                "run_id": item.run_id,
                "dir_label": item.dir_label,
                "file_stem": item.file_stem,
                "includes_raw_values": item.includes_raw_values,
                "masking_applied": item.masking_applied,
                "has_html": item.html_path.as_ref().is_some_and(|p| p.is_file()),
                "has_json": item.json_path.as_ref().is_some_and(|p| p.is_file()),
                "generated_at": item.generated_at,
            })
        })
        .collect();

    Ok(json!({
        "runs": runs,
        "selected_run_id": selected_run_id,
        "detail": detail,
        "exported_reports": exported,
        "trial": bridge.session.is_trial(),
    }))
}

fn inspect_missing_artifacts(
    project_dir: &std::path::Path,
    manifest: &CompareManifest,
    missing_inputs: &[String],
) -> Vec<Value> {
    let mut missing = Vec::new();
    for input_id in missing_inputs {
        missing.push(json!({
            "kind": "input",
            "id": input_id,
            "label": format!("缺失原始输入附件（{input_id}）"),
            "detail": "原件已被移除或不可访问，无法复跑",
        }));
    }
    if let Some(ref rel_diff) = manifest.diffs_db_relative_path {
        if !project_dir.join(rel_diff).is_file() {
            missing.push(json!({
                "kind": "diffs_db",
                "id": rel_diff,
                "label": format!("缺失差异库制品（{rel_diff}）"),
                "detail": "仅保留运行清单摘要，无法展示完整明细或复跑",
            }));
        }
    }
    if let Some(ref rel_snap) = manifest.snapshots_db_relative_path {
        if !project_dir.join(rel_snap).is_file() {
            missing.push(json!({
                "kind": "snapshots_db",
                "id": rel_snap,
                "label": format!("缺失快照库制品（{rel_snap}）"),
                "detail": "无法读取快照详情或复跑",
            }));
        }
    }
    missing
}

fn export_report(bridge: &mut Bridge, params: &Value) -> Result<Value, String> {
    reject_paths(params, "报告导出不接受路径参数")?;
    let req: ExportReportParams =
        serde_json::from_value(params.clone()).map_err(|_| "无效报告导出参数")?;
    validate_identifier(&req.run_id, "运行标识")?;
    if req.include_raw_values && !req.confirm_sensitive {
        return Err("包含字段原值前必须显式确认敏感数据提示".into());
    }

    let format = match req.format.as_deref().unwrap_or("both") {
        "both" => ReportExportFormat::Both,
        "html" => ReportExportFormat::Html,
        "json" => ReportExportFormat::Json,
        _ => return Err("导出格式仅支持 both、html 或 json".into()),
    };

    let (out_dir, dir_label) = if let Some(ref dir_id) = req.dir_id {
        let dir = bridge.resolve_dir(dir_id)?;
        let name = dir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("已选目录")
            .to_string();
        (dir, name)
    } else {
        let slot = req.slot.as_deref().unwrap_or("export_1");
        validate_identifier(slot, "导出目录槽位")?;
        let root = bridge.session.opened()?.root().to_path_buf();
        (root.join("exports").join(slot), format!("exports/{slot}"))
    };

    let file_stem = req
        .file_stem
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let Some(stem) = file_stem {
        validate_identifier(stem, "报告文件名")?;
    }

    let options = ReportBuildOptions {
        include_raw_values: req.include_raw_values,
        ..ReportBuildOptions::default()
    };
    let store = bridge.session.opened()?;
    let exported = export_run_report(
        store,
        &req.run_id,
        &out_dir,
        file_stem,
        format,
        &options,
        &OsSpaceChecker,
    )
    .map_err(|e| e.to_string())?;

    let mut json_path = None;
    let mut html_path = None;
    let mut files_meta = Vec::new();
    for file in &exported.files {
        if file.format == "json" {
            json_path = Some(file.path.clone());
        } else if file.format == "html" {
            html_path = Some(file.path.clone());
        }
        let file_name = file
            .path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("report")
            .to_string();
        files_meta.push(json!({
            "format": file.format,
            "file_name": file_name,
            "size_bytes": file.size_bytes,
            "digest": file.digest,
        }));
    }

    let stem_used = file_stem
        .map(str::to_string)
        .unwrap_or_else(|| format!("report_{}", req.run_id));
    let report_id = exported.report_id.clone();
    bridge.reports.exported.insert(
        report_id.clone(),
        ExportedReportEntry {
            report_id: report_id.clone(),
            run_id: req.run_id.clone(),
            dir_label: dir_label.clone(),
            file_stem: stem_used.clone(),
            json_path,
            html_path,
            includes_raw_values: exported.includes_raw_values,
            masking_applied: exported.masking_applied,
            generated_at: exported.generated_at.clone(),
        },
    );
    bridge.reports.order.push(report_id.clone());

    Ok(json!({
        "report_id": report_id,
        "run_id": req.run_id,
        "dir_label": dir_label,
        "file_stem": stem_used,
        "masking_applied": exported.masking_applied,
        "includes_raw_values": exported.includes_raw_values,
        "contains_attachments": false,
        "files": files_meta,
        "generated_at": exported.generated_at,
    }))
}

fn open_local_report_summary(bridge: &mut Bridge, params: &Value) -> Result<Value, String> {
    reject_paths(params, "打开本地报告摘要只接受已登记报告标识")?;
    let req: OpenReportParams =
        serde_json::from_value(params.clone()).map_err(|_| "缺少报告标识")?;
    let entry = bridge
        .reports
        .exported
        .get(&req.report_id)
        .ok_or("找不到已登记的导出报告")?;
    let json_path = entry
        .json_path
        .as_ref()
        .ok_or("该导出不包含 JSON 摘要文件")?;
    if !json_path.is_file() {
        return Err("本地 JSON 报告文件已遗失".into());
    }
    let raw_json = fs::read_to_string(json_path).map_err(|e| e.to_string())?;
    let model: ReportSummaryModel = serde_json::from_str(&raw_json).map_err(|e| e.to_string())?;
    let json_digest = sha256_file_prefixed(json_path)?;
    let (html_readable, html_digest, html_size) = match &entry.html_path {
        Some(path) if path.is_file() => {
            let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
            let valid_html = text.contains("<!DOCTYPE html>") || text.contains("<html");
            (valid_html, sha256_file_prefixed(path).ok(), text.len())
        }
        _ => (false, None, 0),
    };
    Ok(json!({
        "report_id": entry.report_id,
        "dir_label": entry.dir_label,
        "file_stem": entry.file_stem,
        "run_id": model.run.run_id,
        "mode": model.run.mode,
        "outcome": model.run.outcome,
        "masking_applied": model.masking_applied,
        "includes_raw_values": model.includes_raw_values,
        "total_diff_items": model.truncation.total_diff_items,
        "shown_diff_items": model.truncation.shown_diff_items,
        "limitations": model.limitations,
        "preview_items": model.preview_items,
        "json_digest": json_digest,
        "html_readable": html_readable,
        "html_digest": html_digest,
        "html_size": html_size,
    }))
}

fn simulate_missing_artifact(bridge: &mut Bridge, params: &Value) -> Result<Value, String> {
    reject_paths(params, "缺失制品模拟不接受路径参数")?;
    if !bridge.session.is_trial() {
        return Err("仅试用项目支持模拟缺失制品".into());
    }
    let req: SimulateMissingParams =
        serde_json::from_value(params.clone()).map_err(|_| "无效模拟参数")?;
    validate_identifier(&req.run_id, "运行标识")?;
    let project_dir = bridge.session.writable()?.root().to_path_buf();
    let manifest_path = project_dir
        .join("runs")
        .join(&req.run_id)
        .join("compare_manifest.json");
    if !manifest_path.is_file() {
        return Err("找不到该运行的比较清单".into());
    }
    let manifest: CompareManifest =
        serde_json::from_slice(&fs::read(&manifest_path).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
    match req.target.as_str() {
        "diffs" => {
            let rel = manifest
                .diffs_db_relative_path
                .ok_or("该运行没有差异库制品")?;
            let path = project_dir.join(&rel);
            if path.is_file() {
                fs::remove_file(&path).map_err(|e| e.to_string())?;
            }
            Ok(json!({ "removed": rel }))
        }
        _ => Err("不支持的模拟目标".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::progress::Journal;
    use datarepro_core::contract::EnvelopeRequest;
    use std::path::Path;
    use std::sync::MutexGuard;

    struct Isolated {
        _guard: MutexGuard<'static, ()>,
        old: Option<std::ffi::OsString>,
        dir: PathBuf,
    }

    impl Isolated {
        fn new() -> Self {
            let guard = crate::run_center::ADAPTER_TEST_LOCK
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let dir = std::env::temp_dir().join(format!("datarepro-rep-{}", uuid::Uuid::new_v4()));
            fs::create_dir_all(&dir).unwrap();
            let old = std::env::var_os("LOCALAPPDATA");
            std::env::set_var("LOCALAPPDATA", &dir);
            Self {
                _guard: guard,
                old,
                dir,
            }
        }
    }

    impl Drop for Isolated {
        fn drop(&mut self) {
            match &self.old {
                Some(v) => std::env::set_var("LOCALAPPDATA", v),
                None => std::env::remove_var("LOCALAPPDATA"),
            }
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    fn exec(bridge: &mut Bridge, operation: &str, params: Value) -> Result<Value, String> {
        let req: EnvelopeRequest = serde_json::from_value(json!({
            "protocol": 1,
            "request_id": format!("req-{}", uuid::Uuid::new_v4().simple()),
            "operation": operation,
            "params": params,
        }))
        .unwrap();
        bridge
            .execute(&req, None)
            .map(|env| env.data.unwrap_or(Value::Null))
    }

    #[test]
    fn default_export_masks_values_blocks_overwrite_reexports_and_locates_missing_artifact() {
        let _iso = Isolated::new();
        let mut bridge = Bridge::new(Journal::open(Path::new(":memory:")).unwrap());
        exec(&mut bridge, "start_diff_trial", json!({})).unwrap();
        crate::diff_workbench::run_s1_compare_for_test(&mut bridge).unwrap();

        assert!(exec(
            &mut bridge,
            "export_report",
            json!({"run_id": "x", "out_dir": "C:\\tmp"}),
        )
        .is_err());

        let center = exec(&mut bridge, "load_report_center", json!({})).unwrap();
        let run_id = center["selected_run_id"].as_str().unwrap().to_string();
        assert_eq!(center["detail"]["has_missing_artifacts"], false);
        assert_eq!(center["detail"]["replayable"], true);
        assert!(center["detail"]["sensitive_attachment_warning"]
            .as_str()
            .unwrap()
            .contains("不含原附件"));

        // 1. 默认导出（slot_a）：不含原附件与原值，不含绝对路径
        let first = exec(
            &mut bridge,
            "export_report",
            json!({
                "run_id": run_id,
                "slot": "slot_a",
                "file_stem": "s1_report",
                "format": "both"
            }),
        )
        .unwrap();
        assert_eq!(first["masking_applied"], true);
        assert_eq!(first["includes_raw_values"], false);
        assert_eq!(first["contains_attachments"], false);
        let first_id = first["report_id"].as_str().unwrap().to_string();

        // 校验导出目录里只有 html/json，不含 csv 原附件，且文本不含原货号 00123 和盘符路径
        let project_root = bridge.session.opened().unwrap().root().to_path_buf();
        let slot_a_dir = project_root.join("exports").join("slot_a");
        let files_in_a: Vec<String> = fs::read_dir(&slot_a_dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
            .collect();
        assert!(!files_in_a.iter().any(|name| name.ends_with(".csv")));
        let json_text = fs::read_to_string(slot_a_dir.join("s1_report.json")).unwrap();
        let html_text = fs::read_to_string(slot_a_dir.join("s1_report.html")).unwrap();
        assert!(!json_text.contains("00123"), "{json_text}");
        assert!(!html_text.contains("00123"), "{html_text}");
        assert!(!json_text.contains("Item-123-Plain"), "{json_text}");
        assert!(!json_text.contains(":\\"), "{json_text}");

        // 2. 同目录冲突拒绝覆盖
        let conflict = exec(
            &mut bridge,
            "export_report",
            json!({
                "run_id": run_id,
                "slot": "slot_a",
                "file_stem": "s1_report",
                "format": "both"
            }),
        )
        .unwrap_err();
        assert!(conflict.contains("已存在，拒绝覆盖"), "{conflict}");

        // 3. 换目录（slot_b）重导后两份报告均可读
        let second = exec(
            &mut bridge,
            "export_report",
            json!({
                "run_id": run_id,
                "slot": "slot_b",
                "file_stem": "s1_report",
                "format": "both"
            }),
        )
        .unwrap();
        let second_id = second["report_id"].as_str().unwrap().to_string();

        let sum1 = exec(
            &mut bridge,
            "open_local_report_summary",
            json!({"report_id": first_id}),
        )
        .unwrap();
        let sum2 = exec(
            &mut bridge,
            "open_local_report_summary",
            json!({"report_id": second_id}),
        )
        .unwrap();
        assert_eq!(sum1["html_readable"], true);
        assert_eq!(sum2["html_readable"], true);
        assert_eq!(sum1["masking_applied"], true);
        assert_eq!(sum2["masking_applied"], true);

        // 4. 缺失制品时精准定位且明确标注不可复跑
        exec(
            &mut bridge,
            "simulate_missing_artifact",
            json!({"run_id": run_id, "target": "diffs"}),
        )
        .unwrap();
        let after_missing =
            exec(&mut bridge, "load_report_center", json!({"run_id": run_id})).unwrap();
        assert_eq!(after_missing["detail"]["has_missing_artifacts"], true);
        assert_eq!(after_missing["detail"]["replayable"], false);
        assert!(after_missing["detail"]["replay_label"]
            .as_str()
            .unwrap()
            .contains("不可复跑"));
        assert!(!after_missing["detail"]["missing_artifacts"]
            .as_array()
            .unwrap()
            .is_empty());
    }
}
