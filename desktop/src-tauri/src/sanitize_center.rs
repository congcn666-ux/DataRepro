//! D7-04：桌面受限桥——脱敏副本列选择预览、两轮独立复验与本地导出（F12 / F15 / F16）。
//!
//! 严禁前端传入本地路径参数，仅接受已登记运行标识、列名、安全文件前缀与目录槽位。
//! 支持 M4 分享增强开关；关闭时自动退化回不含样本与原值的 V1 默认脱敏摘要。

use crate::bridge::Bridge;
use datarepro_core::rules::CompareContract;
use datarepro_core::tabular::CsvReadOptions;
use datarepro_infra::adapter_registry::AdapterRef;
use datarepro_infra::compare_service::CompareManifest;
use datarepro_infra::sanitize_export::{
    export_sanitized_bundle, preview_sanitize_plan, SanitizeExportReport, SanitizeExportRequest,
};
use datarepro_infra::sanitize_verify::SanitizeVerifyRequest;
use datarepro_infra::target_store::load_run_target;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{fs, path::PathBuf};

pub struct SanitizeCenterState {
    pub extension_enabled: bool,
    pub exports: Vec<SanitizeExportReport>,
}

impl Default for SanitizeCenterState {
    fn default() -> Self {
        Self {
            extension_enabled: true,
            exports: Vec::new(),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LoadSanitizeParams {
    #[serde(default)]
    run_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PreviewSelectionParams {
    #[serde(default)]
    run_id: Option<String>,
    columns: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExportSanitizeParams {
    #[serde(default)]
    run_id: Option<String>,
    #[serde(default)]
    columns: Vec<String>,
    #[serde(default)]
    slot: Option<String>,
    #[serde(default)]
    file_stem: Option<String>,
    #[serde(default)]
    include_sample: bool,
    #[serde(default)]
    cancel: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ToggleExtensionParams {
    enabled: bool,
}

pub fn handle(bridge: &mut Bridge, operation: &str, params: &Value) -> Result<Value, String> {
    match operation {
        "load_sanitize_center" => load_sanitize_center(bridge, params),
        "preview_sanitize_selection" => preview_sanitize_selection(bridge, params),
        "export_sanitized_copy" => export_sanitized_copy(bridge, params),
        "toggle_share_extension" => toggle_share_extension(bridge, params),
        _ => Err("未登记的桌面操作".into()),
    }
}

fn reject_paths(params: &Value, message: &str) -> Result<(), String> {
    let obj = params.as_object().ok_or(message)?;
    if obj.keys().any(|key| {
        matches!(
            key.as_str(),
            "path" | "dir" | "out_dir" | "file" | "sample" | "output" | "target_path"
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

fn toggle_share_extension(bridge: &mut Bridge, params: &Value) -> Result<Value, String> {
    reject_paths(params, "切换分享增强扩展不接受路径参数")?;
    let req: ToggleExtensionParams =
        serde_json::from_value(params.clone()).map_err(|_| "无效开关参数")?;
    bridge.sanitize.extension_enabled = req.enabled;
    load_sanitize_center(bridge, &json!({}))
}

struct SanitizeRunContext {
    project_dir: PathBuf,
    run_id: String,
    sample_path: PathBuf,
    seed_path: Option<PathBuf>,
    left_adapter: Option<AdapterRef>,
    right_adapter: Option<AdapterRef>,
    contract: CompareContract,
    frozen_contract_json: String,
    target: datarepro_core::target::FrozenTarget,
}

fn resolve_context(
    bridge: &Bridge,
    requested_run_id: Option<String>,
) -> Result<Option<SanitizeRunContext>, String> {
    let store = bridge.session.opened()?;
    let project_dir = store.root().to_path_buf();
    let run_id = requested_run_id
        .or_else(|| bridge.session.run.last_run.clone())
        .unwrap_or_default();
    if run_id.is_empty() {
        return Ok(None);
    }
    validate_identifier(&run_id, "运行标识")?;
    let manifest_path = project_dir
        .join("runs")
        .join(&run_id)
        .join("compare_manifest.json");
    if !manifest_path.is_file() {
        return Ok(None);
    }
    let manifest: CompareManifest =
        serde_json::from_slice(&fs::read(&manifest_path).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
    let rev = store
        .get_profile_revision(&manifest.profile_id, manifest.profile_revision)
        .map_err(|e| e.to_string())?;
    let contract: CompareContract =
        serde_json::from_str(&rev.config_json).map_err(|e| e.to_string())?;
    let Ok(target) = load_run_target(&project_dir, &run_id) else {
        return Ok(None);
    };

    // 优先使用最近一次已完成的约简精简样本，其次退回当前运行原输入
    let sample_path = bridge
        .reduce
        .last_run_id
        .as_deref()
        .and_then(|id| bridge.reduce.runs.get(id))
        .and_then(|view| view.sample_artifact_id.as_deref())
        .and_then(|aid| bridge.reduce.sample_path(aid).ok())
        .filter(|p| p.is_file())
        .or_else(|| bridge.session.run.input.clone().filter(|p| p.is_file()))
        .ok_or("未找到已登记的样本文件，请先完成比对与目标冻结")?;

    let left_adapter = bridge.session.run.left.clone();
    let right_adapter = bridge.session.run.right.clone();

    Ok(Some(SanitizeRunContext {
        project_dir,
        run_id,
        sample_path,
        seed_path: bridge.session.run.seed.clone(),
        left_adapter,
        right_adapter,
        contract,
        frozen_contract_json: rev.config_json,
        target,
    }))
}

fn load_sanitize_center(bridge: &mut Bridge, params: &Value) -> Result<Value, String> {
    reject_paths(params, "读取脱敏分享页不接受路径参数")?;
    let req: LoadSanitizeParams =
        serde_json::from_value(params.clone()).map_err(|_| "无效脱敏预览参数")?;
    let ctx = resolve_context(bridge, req.run_id)?;
    let Some(ctx) = ctx else {
        return Ok(json!({
            "ready": false,
            "extension_enabled": bridge.sanitize.extension_enabled,
            "reason": "请先在差异工作台冻结目标并完成约简或准备双导入运行，再预览可替换列与脱敏副本导出。",
            "exports": bridge.sanitize.exports,
            "network_transmission_enabled": false,
            "claims_full_anonymization": false,
        }));
    };

    let preview = preview_sanitize_plan(
        &ctx.sample_path,
        &ctx.contract,
        &ctx.target,
        None,
        None,
        &CsvReadOptions::default(),
    )
    .map_err(|e| e.to_string())?;

    Ok(json!({
        "ready": true,
        "run_id": ctx.run_id,
        "extension_enabled": bridge.sanitize.extension_enabled,
        "sample_file_name": ctx
            .sample_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("sample.csv"),
        "preview": preview,
        "exports": bridge.sanitize.exports,
        "network_transmission_enabled": false,
        "claims_full_anonymization": false,
    }))
}

fn preview_sanitize_selection(bridge: &mut Bridge, params: &Value) -> Result<Value, String> {
    reject_paths(params, "预演替换列不接受路径参数")?;
    let req: PreviewSelectionParams =
        serde_json::from_value(params.clone()).map_err(|_| "无效列选择预演参数")?;
    let ctx =
        resolve_context(bridge, req.run_id)?.ok_or("当前尚未冻结组合目标，无法预演脱敏替换列")?;
    let preview = preview_sanitize_plan(
        &ctx.sample_path,
        &ctx.contract,
        &ctx.target,
        None,
        Some(&req.columns),
        &CsvReadOptions::default(),
    )
    .map_err(|e| e.to_string())?;
    if !preview.rejections.is_empty() {
        let detail = preview
            .rejections
            .iter()
            .map(|r| format!("{}（{}）：{}", r.column, r.classification, r.reason))
            .collect::<Vec<_>>()
            .join("；");
        return Err(format!("所选列被依赖保护拦截：{detail}"));
    }
    Ok(json!({
        "run_id": ctx.run_id,
        "preview": preview,
    }))
}

fn export_sanitized_copy(bridge: &mut Bridge, params: &Value) -> Result<Value, String> {
    reject_paths(params, "脱敏导出不接受路径参数")?;
    let req: ExportSanitizeParams =
        serde_json::from_value(params.clone()).map_err(|_| "无效脱敏导出参数")?;
    if req.cancel {
        return Err("已取消脱敏导出，未写入或覆盖任何文件".into());
    }
    let ctx =
        resolve_context(bridge, req.run_id)?.ok_or("当前尚未冻结组合目标，无法执行脱敏副本导出")?;

    let slot = req.slot.as_deref().unwrap_or("sanitize_1");
    validate_identifier(slot, "导出槽位")?;
    let file_stem = req
        .file_stem
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("share_bundle")
        .to_string();
    validate_identifier(&file_stem, "导出文件名")?;

    let out_dir = ctx.project_dir.join("exports").join(slot);
    let left_adapter = ctx
        .left_adapter
        .ok_or("缺少左侧受信适配器绑定，无法执行两轮重放复验")?;
    let right_adapter = ctx
        .right_adapter
        .ok_or("缺少右侧受信适配器绑定，无法执行两轮重放复验")?;
    let seed_path = ctx
        .seed_path
        .ok_or("缺少共用种子文件，无法执行两轮重放复验")?;

    let work_root = std::env::temp_dir().join(format!(
        "datarepro-desktop-sanitize-{}",
        uuid::Uuid::new_v4().simple()
    ));
    let ext = ctx
        .sample_path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("csv");
    let staged_copy = work_root.join(format!("staged.{ext}"));

    let export_req = SanitizeExportRequest {
        project_dir: ctx.project_dir.clone(),
        run_id: ctx.run_id.clone(),
        verify_request: SanitizeVerifyRequest {
            original_path: ctx.sample_path.clone(),
            sanitized_output_path: staged_copy,
            seed_path,
            left_adapter,
            right_adapter,
            contract: ctx.contract,
            frozen_contract_json: Some(ctx.frozen_contract_json),
            target: ctx.target,
            template_deps: None,
            selected_columns: req.columns,
            verify_work_root: work_root.clone(),
            timeout_ms: 20_000,
            csv_options: CsvReadOptions::default(),
        },
        out_dir,
        file_stem,
        include_sanitized_sample: req.include_sample,
        extension_enabled: bridge.sanitize.extension_enabled,
        cancelled: false,
    };

    let result = export_sanitized_bundle(&export_req);
    let _ = fs::remove_dir_all(&work_root);
    let report = result.map_err(|e| e.to_string())?;
    bridge.sanitize.exports.insert(0, report.clone());
    Ok(json!({
        "export": report,
        "exports": bridge.sanitize.exports,
        "extension_enabled": bridge.sanitize.extension_enabled,
    }))
}

#[cfg(test)]
mod tests {
    use crate::bridge::Bridge;
    use crate::progress::Journal;
    use datarepro_core::contract::EnvelopeRequest;
    use serde_json::{json, Value};

    fn exec(bridge: &mut Bridge, operation: &str, params: Value) -> Result<Value, String> {
        let req: EnvelopeRequest = serde_json::from_value(json!({
            "operation": operation,
            "protocol": 1,
            "request_id": format!("req-{operation}"),
            "params": params,
        }))
        .unwrap();
        let env = bridge.execute(&req, None)?;
        if env.ok {
            Ok(env.data.unwrap_or(Value::Null))
        } else {
            Err(env.summary)
        }
    }

    #[test]
    fn desktop_sanitize_center_preview_export_conflict_cancel_and_degrade() {
        let _guard = crate::run_center::ADAPTER_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let root = std::env::temp_dir().join(format!("d7-04-desk-{}", uuid::Uuid::new_v4()));
        let user = root.join("localdata");
        std::fs::create_dir_all(&user).unwrap();
        let prev_local = std::env::var_os("LOCALAPPDATA");
        std::env::set_var("LOCALAPPDATA", &user);

        let journal = Journal::open(&root.join("progress.sqlite")).unwrap();
        let mut bridge = Bridge::with_trial_root(journal, root.join("trials"));

        // 1. 启动 S1 差异试用并执行比对、冻结双条件目标
        exec(&mut bridge, "start_diff_trial", json!({})).unwrap();
        crate::diff_workbench::run_s1_compare_for_test(&mut bridge).unwrap();
        let wb = exec(&mut bridge, "load_diff_workbench", json!({"page_size": 20})).unwrap();
        let ids: Vec<String> = wb["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|item| {
                let kind = item["kind"].as_str()?;
                let key = item["key"].as_str()?;
                let field = item["field"].as_str();
                if (kind == "missing" && key == "00123")
                    || (kind == "modified" && key == "123" && field == Some("amount"))
                {
                    Some(item["diff_id"].as_str()?.to_string())
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(ids.len(), 2);
        for id in &ids {
            exec(
                &mut bridge,
                "select_diff",
                json!({"diff_id": id, "selected": true}),
            )
            .unwrap();
        }
        exec(&mut bridge, "start_replay", json!({})).unwrap();

        // 2. 加载脱敏分享页并验证拒绝选择业务键 sku 与路径注入
        assert!(exec(
            &mut bridge,
            "export_sanitized_copy",
            json!({"columns": ["product_name"], "out_dir": "C:\\tmp"}),
        )
        .is_err());
        let loaded = exec(&mut bridge, "load_sanitize_center", json!({})).unwrap();
        assert_eq!(loaded["ready"], true);
        assert_eq!(loaded["network_transmission_enabled"], false);
        assert_eq!(loaded["claims_full_anonymization"], false);
        let err = exec(
            &mut bridge,
            "preview_sanitize_selection",
            json!({"columns": ["sku"]}),
        )
        .unwrap_err();
        assert!(err.contains("依赖保护拦截"), "{err}");

        // 3. 合法选择非关键列 product_name 并导出含脱敏复验副本
        let preview = exec(
            &mut bridge,
            "preview_sanitize_selection",
            json!({"columns": ["product_name"]}),
        )
        .unwrap();
        assert!(
            preview["preview"]["selection_preview"]["anonymization_disclaimer"]
                .as_str()
                .unwrap()
                .contains("不能宣称已完全匿名")
        );

        let exported = exec(
            &mut bridge,
            "export_sanitized_copy",
            json!({
                "columns": ["product_name"],
                "slot": "san_slot_1",
                "file_stem": "s1_share",
                "include_sample": true
            }),
        )
        .unwrap();
        assert_eq!(
            exported["export"]["reproducible_copy_ready"], true,
            "exported={exported:#}"
        );
        assert_eq!(
            exported["export"]["attachment_scope"],
            "sanitized_copy_and_summary"
        );
        assert_eq!(exported["export"]["mapping_exported"], false);
        assert_eq!(exported["export"]["claims_full_anonymization"], false);

        // 4. 同槽位同名再次导出必须被拒绝不覆盖，取消亦不覆盖
        let conflict = exec(
            &mut bridge,
            "export_sanitized_copy",
            json!({
                "columns": ["product_name"],
                "slot": "san_slot_1",
                "file_stem": "s1_share",
                "include_sample": true
            }),
        )
        .unwrap_err();
        assert!(conflict.contains("已存在"), "{conflict}");

        let cancelled = exec(
            &mut bridge,
            "export_sanitized_copy",
            json!({
                "columns": ["product_name"],
                "slot": "san_slot_2",
                "file_stem": "s1_cancel",
                "include_sample": true,
                "cancel": true
            }),
        )
        .unwrap_err();
        assert!(cancelled.contains("已取消"), "{cancelled}");

        // 5. 禁用分享增强扩展后退化回不含样本的 V1 默认脱敏摘要
        exec(
            &mut bridge,
            "toggle_share_extension",
            json!({"enabled": false}),
        )
        .unwrap();
        let degraded = exec(
            &mut bridge,
            "export_sanitized_copy",
            json!({
                "columns": ["product_name"],
                "slot": "san_slot_v1",
                "file_stem": "v1_only",
                "include_sample": true
            }),
        )
        .unwrap();
        assert_eq!(degraded["export"]["degraded_to_v1_summary"], true);
        assert_eq!(degraded["export"]["attachment_scope"], "v1_summary_only");
        assert_eq!(degraded["export"]["reproducible_copy_ready"], false);

        match prev_local {
            Some(v) => std::env::set_var("LOCALAPPDATA", v),
            None => std::env::remove_var("LOCALAPPDATA"),
        }
        let _ = std::fs::remove_dir_all(&root);
    }
}
