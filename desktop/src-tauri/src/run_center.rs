use crate::bridge::Bridge;
use crate::project::{Session, S0_CONTRACT, S0_LEFT};
use datarepro_core::project::{ProjectMode, RetentionPolicy};
use datarepro_core::ADAPTER_PROTOCOL_VERSION;
use datarepro_infra::adapter_registry::{
    AdapterFormat, AdapterRef, AdapterRegistry, AdapterSpec, Registration, RegistryError,
};
use datarepro_infra::adapter_selfcheck::run_self_check;
use datarepro_infra::dual_compare::{run_dual_import_compare, DualImportCompareRequest};
use datarepro_infra::history_store::HistoryQueryFilter;
use datarepro_infra::invocation::FrozenInputs;
use datarepro_infra::project_store::ProjectStore;
use datarepro_infra::run_control::{query_run_status, request_run_cancel};
use serde_json::{json, Value};
use std::{
    collections::{BTreeSet, HashMap},
    fs,
    path::PathBuf,
    time::Instant,
};

const SEED_BYTES: &[u8] = b"datarepro-desktop-seed";
const EMPTY_CSV: &str = "sku,product_name,qty,unit_price,amount,updated_at\n";

#[derive(Default)]
pub struct AdapterFiles(HashMap<String, PathBuf>);

impl AdapterFiles {
    pub fn register(&mut self, path: PathBuf) -> Result<(String, String), String> {
        let file = path.canonicalize().map_err(|_| "无法访问所选程序")?;
        if !file.is_file() {
            return Err("请选择适配器程序".into());
        }
        let file_name = file
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or("无法读取所选程序名")?
            .to_string();
        let id = uuid::Uuid::new_v4().to_string();
        self.0.insert(id.clone(), file);
        Ok((id, file_name))
    }

    pub fn path(&self, id: &str) -> Result<PathBuf, String> {
        let path = self.0.get(id).ok_or("未选择此程序")?;
        if path.canonicalize().ok().as_ref() != Some(path) {
            return Err("所选程序已变更，请重新选择".into());
        }
        Ok(path.clone())
    }
}

pub fn pick_adapter_file() -> Result<PathBuf, String> {
    rfd::FileDialog::new()
        .add_filter("适配器程序", &["exe", "bat", "cmd", "py", "jar"])
        .pick_file()
        .ok_or_else(|| "未选择程序".into())
}

pub fn handle(bridge: &mut Bridge, operation: &str, params: &Value) -> Result<Value, String> {
    match operation {
        "register_adapter" => register_adapter(bridge, params),
        "bind_run_adapter" => bind_run_adapter(bridge, params),
        "bind_run_input" => bind_picked(bridge, params, true),
        "bind_run_seed" => bind_picked(bridge, params, false),
        "start_run_trial" => {
            reject_paths(params, "运行试用入口不接受路径参数")?;
            if params.as_object().is_none_or(|p| !p.is_empty()) {
                return Err("运行试用入口不接受路径参数".into());
            }
            start_run_trial(bridge)
        }
        "load_run_center" => {
            if params.as_object().is_none_or(|p| !p.is_empty()) {
                return Err("运行中心不接受路径参数".into());
            }
            load_run_center(bridge)
        }
        "check_run_adapters" => {
            if params.as_object().is_none_or(|p| !p.is_empty()) {
                return Err("指纹核对不接受路径参数".into());
            }
            check_run_adapters(bridge)
        }
        "start_self_check" => start_self_check(bridge, params),
        "query_compare_status" => query_compare_status(bridge, params),
        "cancel_compare" => cancel_compare(bridge, params),
        "switch_offline" => {
            if params.as_object().is_none_or(|p| !p.is_empty()) {
                return Err("离线入口不接受路径参数".into());
            }
            switch_offline(bridge)
        }
        "prepare_close" => {
            if params.as_object().is_none_or(|p| !p.is_empty()) {
                return Err("关闭确认不接受路径参数".into());
            }
            prepare_close(bridge)
        }
        "confirm_close" => confirm_close(bridge, params),
        _ => Err("未登记的桌面操作".into()),
    }
}

fn reject_paths(params: &Value, message: &str) -> Result<(), String> {
    let obj = params.as_object().ok_or(message)?;
    if obj.keys().any(|key| {
        matches!(
            key.as_str(),
            "path" | "executable" | "seed" | "input" | "dir"
        )
    }) {
        return Err(message.into());
    }
    Ok(())
}

fn register_adapter(bridge: &mut Bridge, params: &Value) -> Result<Value, String> {
    reject_paths(params, "登记适配器不接受路径参数")?;
    if bridge.session.is_readonly() {
        return Err("只读模式禁止写入".into());
    }
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Params {
        artifact_id: String,
        alias: String,
        build_id: String,
        #[serde(default = "default_true")]
        supports_reset: bool,
        #[serde(default)]
        supports_trace: bool,
    }
    fn default_true() -> bool {
        true
    }
    let parsed: Params = serde_json::from_value(params.clone()).map_err(|_| "无效登记参数")?;
    let executable = bridge.adapters.path(&parsed.artifact_id)?;
    let spec = AdapterSpec {
        alias: parsed.alias,
        protocol: ADAPTER_PROTOCOL_VERSION,
        build_id: parsed.build_id,
        formats: BTreeSet::from([AdapterFormat::Csv]),
        allowed_env: BTreeSet::new(),
        supports_reset: parsed.supports_reset,
        supports_trace: parsed.supports_trace,
    };
    let registration = AdapterRegistry::open_user()
        .map_err(|e| e.to_string())?
        .register(spec, &executable, &[])
        .map_err(|e| e.to_string())?;
    Ok(public_registration(&registration))
}

fn bind_run_adapter(bridge: &mut Bridge, params: &Value) -> Result<Value, String> {
    reject_paths(params, "绑定适配器不接受路径参数")?;
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Params {
        side: String,
        alias: String,
        revision: u32,
        fingerprint: String,
    }
    let parsed: Params = serde_json::from_value(params.clone()).map_err(|_| "无效绑定参数")?;
    let reference = AdapterRef {
        alias: parsed.alias,
        revision: parsed.revision,
        fingerprint: parsed.fingerprint,
    };
    check_ref(&reference)?;
    match parsed.side.as_str() {
        "left" => bridge.session.run.left = Some(reference),
        "right" => bridge.session.run.right = Some(reference),
        _ => return Err("未知运行侧".into()),
    }
    load_run_center(bridge)
}

fn bind_picked(bridge: &mut Bridge, params: &Value, input: bool) -> Result<Value, String> {
    reject_paths(params, "绑定运行文件不接受路径参数")?;
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Params {
        artifact_id: String,
    }
    let parsed: Params = serde_json::from_value(params.clone()).map_err(|_| "无效文件标识")?;
    let path = if input {
        bridge.selection_path(&parsed.artifact_id)?
    } else {
        bridge.adapters.path(&parsed.artifact_id)?
    };
    if input {
        bridge.session.run.input = Some(path);
    } else {
        bridge.session.run.seed = Some(path);
    }
    load_run_center(bridge)
}

fn start_run_trial(bridge: &mut Bridge) -> Result<Value, String> {
    fs::create_dir_all(&bridge.trial_root).map_err(|e| e.to_string())?;
    let root = bridge
        .trial_root
        .join(format!("run-trial-{}", uuid::Uuid::new_v4().simple()));
    let (store, meta) = ProjectStore::create(
        &root,
        "运行试用",
        ProjectMode::DualImport,
        RetentionPolicy::WorkSession,
    )
    .map_err(|e| e.to_string())?;
    let work = store.root().join("work");
    let input = work.join("s0_left.csv");
    let seed = work.join("seed.dat");
    fs::write(&input, S0_LEFT).map_err(|e| e.to_string())?;
    fs::write(&seed, SEED_BYTES).map_err(|e| e.to_string())?;
    store
        .register_input_file(&input, "text/csv", None, Some("utf-8"))
        .map_err(|e| e.to_string())?;
    drop(store);
    bridge
        .session
        .open(&root, false)
        .map_err(|e| e.to_string())?;
    bridge.session.mark_trial();
    freeze_trial_contract(&mut bridge.session)?;
    let left = register_sample("sample-a", "datarepro-sample-adapter-a")?;
    let right = register_sample("sample-b", "datarepro-sample-adapter-b")?;
    bridge.session.run.left = Some(left.reference);
    bridge.session.run.right = Some(right.reference);
    bridge.session.run.input = Some(input.canonicalize().map_err(|e| e.to_string())?);
    bridge.session.run.seed = Some(seed.canonicalize().map_err(|e| e.to_string())?);
    Ok(json!({
        "project_id": meta.project_id,
        "name": meta.name,
        "mode": meta.mode,
        "trial": true,
    }))
}

fn freeze_trial_contract(session: &mut Session) -> Result<(), String> {
    let draft = session
        .writable_mut()?
        .save_profile_draft(None, "运行规则", None, None, S0_CONTRACT, "运行试用")
        .map_err(|e| e.to_string())?;
    session
        .writable_mut()?
        .freeze_profile_revision(&draft.draft_id, None)
        .map_err(|e| e.to_string())?;
    Ok(())
}

fn register_sample(alias: &str, bin: &str) -> Result<Registration, String> {
    let executable = find_sample_bin(bin)?;
    AdapterRegistry::open_user()
        .map_err(|e| e.to_string())?
        .register(
            AdapterSpec {
                alias: alias.into(),
                protocol: ADAPTER_PROTOCOL_VERSION,
                build_id: format!("{bin}@{}", env!("CARGO_PKG_VERSION")),
                formats: BTreeSet::from([AdapterFormat::Csv]),
                allowed_env: BTreeSet::new(),
                supports_reset: true,
                supports_trace: true,
            },
            &executable,
            &[],
        )
        .map_err(|e| e.to_string())
}

pub fn find_sample_bin(name: &str) -> Result<PathBuf, String> {
    let file = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    };
    let mut candidates = Vec::new();
    if let Some(dir) = std::env::var_os("DATAREPRO_SAMPLE_DIR") {
        candidates.push(PathBuf::from(dir).join(&file));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("adapters").join(&file));
            candidates.push(dir.join("resources").join("adapters").join(&file));
            candidates.push(dir.join(&file));
            candidates.push(dir.join("../../../target/debug").join(&file));
            candidates.push(dir.join("../../../target/release").join(&file));
        }
    }
    candidates.push(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/debug")
            .join(&file),
    );
    candidates
        .into_iter()
        .find(|path| path.is_file())
        .ok_or_else(|| format!("未找到内置样例适配器 {name}，请先构建 datarepro-sample-adapter"))
}

fn load_run_center(bridge: &mut Bridge) -> Result<Value, String> {
    let store = bridge.session.opened()?;
    let mode = store.meta().map_err(|e| e.to_string())?.mode;
    refresh_latest_run(bridge)?;
    let left = side_view(bridge.session.run.left.as_ref())?;
    let right = side_view(bridge.session.run.right.as_ref())?;
    let seed_digest = bridge
        .session
        .run
        .seed
        .as_ref()
        .and_then(|path| datarepro_infra::hash::sha256_file_prefixed(path).ok());
    let duration_ms = bridge.session.run.duration_ms.or_else(|| {
        bridge
            .session
            .run
            .started
            .map(|started| started.elapsed().as_millis() as u64)
    });
    let status = current_status(bridge)?;
    let fake_diff = status.as_ref().is_some_and(|item| {
        item["show_diffs"] == false && item["total_diff_items"].as_u64() == Some(0)
    });
    Ok(json!({
        "mode": mode,
        "readonly": bridge.session.is_readonly(),
        "trial": bridge.session.is_trial(),
        "left": left,
        "right": right,
        "seed_digest": seed_digest,
        "input_name": bridge.session.run.input.as_ref().and_then(|p| p.file_name()).and_then(|n| n.to_str()),
        "seed_name": bridge.session.run.seed.as_ref().and_then(|p| p.file_name()).and_then(|n| n.to_str()),
        "run": status,
        "duration_ms": duration_ms,
        "recycle": bridge.session.run.recycle,
        "close_pending": bridge.session.run.close_pending,
        "active": bridge.jobs_active,
        "offline_available": true,
        "hide_fake_diffs": fake_diff || status.as_ref().is_some_and(|item| item["failed_sides"].as_array().is_some_and(|s| !s.is_empty())),
    }))
}

fn side_view(reference: Option<&AdapterRef>) -> Result<Value, String> {
    let Some(reference) = reference else {
        return Ok(Value::Null);
    };
    match AdapterRegistry::resolve_user(reference) {
        Ok(verified) => Ok(json!({
            "alias": verified.registration.reference.alias,
            "revision": verified.registration.reference.revision,
            "fingerprint": verified.registration.reference.fingerprint,
            "executable_digest": verified.registration.executable_digest,
            "supports_reset": verified.registration.spec.supports_reset,
            "supports_trace": verified.registration.spec.supports_trace,
            "reusable": true,
        })),
        Err(RegistryError::Changed) => Ok(json!({
            "alias": reference.alias,
            "revision": reference.revision,
            "fingerprint": reference.fingerprint,
            "reusable": false,
            "block_reason": "版本被替换，阻止复用",
        })),
        Err(err) => Ok(json!({
            "alias": reference.alias,
            "revision": reference.revision,
            "fingerprint": reference.fingerprint,
            "reusable": false,
            "block_reason": err.to_string(),
        })),
    }
}

fn check_ref(reference: &AdapterRef) -> Result<Registration, String> {
    AdapterRegistry::resolve_user(reference)
        .map(|verified| verified.registration)
        .map_err(|err| match err {
            RegistryError::Changed => "版本被替换，阻止复用".into(),
            other => other.to_string(),
        })
}

fn check_run_adapters(bridge: &mut Bridge) -> Result<Value, String> {
    let left = bridge
        .session
        .run
        .left
        .clone()
        .ok_or("尚未选择左侧适配器")?;
    let right = bridge
        .session
        .run
        .right
        .clone()
        .ok_or("尚未选择右侧适配器")?;
    let left_reg = check_ref(&left)?;
    let right_reg = check_ref(&right)?;
    Ok(json!({
        "left": public_registration(&left_reg),
        "right": public_registration(&right_reg),
        "reusable": true,
    }))
}

fn start_self_check(bridge: &mut Bridge, params: &Value) -> Result<Value, String> {
    reject_paths(params, "接入自检不接受路径参数")?;
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Params {
        side: String,
    }
    let parsed: Params = serde_json::from_value(params.clone()).map_err(|_| "无效自检参数")?;
    let reference = match parsed.side.as_str() {
        "left" => bridge.session.run.left.clone(),
        "right" => bridge.session.run.right.clone(),
        _ => return Err("未知运行侧".into()),
    }
    .ok_or("尚未选择该侧适配器")?;
    check_ref(&reference)?;
    let store = bridge.session.writable()?;
    let seed = bridge.session.run.seed.clone().ok_or("尚未选择种子")?;
    let work = store.root().join("work");
    fs::create_dir_all(&work).map_err(|e| e.to_string())?;
    let empty = work.join("selfcheck-empty.csv");
    let small = work.join("selfcheck-small.csv");
    fs::write(&empty, EMPTY_CSV).map_err(|e| e.to_string())?;
    let small_body = S0_LEFT.lines().take(3).collect::<Vec<_>>().join("\n") + "\n";
    fs::write(&small, small_body).map_err(|e| e.to_string())?;
    let empty_inputs = FrozenInputs::freeze(&empty, &seed).map_err(|e| e.to_string())?;
    let small_inputs = FrozenInputs::freeze(&small, &seed).map_err(|e| e.to_string())?;
    let report = run_self_check(store.root(), &empty_inputs, &small_inputs, &reference)
        .map_err(|e| e.to_string())?;
    Ok(json!({
        "side": parsed.side,
        "stable": report.stable,
        "reduction_allowed": report.reduction_allowed,
        "reset_declared": report.reset_declared,
        "diffs": report.diffs,
    }))
}

pub fn prepare_dual_run(bridge: &mut Bridge) -> Result<DualImportCompareRequest, String> {
    if bridge.session.is_readonly() {
        return Err("只读模式禁止写入".into());
    }
    check_run_adapters(bridge)?;
    let store = bridge.session.writable()?;
    if store.meta().map_err(|e| e.to_string())?.mode != ProjectMode::DualImport {
        return Err("快照项目不能执行双导入，请改走离线入口".into());
    }
    let input = bridge.session.run.input.clone().ok_or("尚未选择原始输入")?;
    let seed = bridge.session.run.seed.clone().ok_or("尚未选择种子")?;
    let latest = bridge.session.latest_revision()?;
    let (contract_path, profile_id, profile_revision) = if let Some(rev) = latest {
        (None, Some(rev.profile_id), Some(rev.revision))
    } else {
        let path = store.root().join("work").join("desktop-run-contract.json");
        fs::write(&path, S0_CONTRACT).map_err(|e| e.to_string())?;
        (Some(path), None, None)
    };
    Ok(DualImportCompareRequest {
        project_dir: store.root().to_path_buf(),
        input_path: input,
        seed_path: seed,
        left_adapter: bridge.session.run.left.clone().unwrap(),
        right_adapter: bridge.session.run.right.clone().unwrap(),
        contract_path,
        profile_id,
        profile_revision,
        baseline_label: "sample-a".into(),
        candidate_label: "sample-b".into(),
        request_reduce: false,
        timeout_ms: 30_000,
    })
}

pub fn finish_dual_run(
    bridge: &mut Bridge,
    result: Result<
        datarepro_infra::compare_service::CompareRunResult,
        datarepro_infra::compare_service::CompareFailure,
    >,
) {
    bridge.jobs_active = false;
    if let Some(started) = bridge.session.run.started {
        bridge.session.run.duration_ms = Some(started.elapsed().as_millis() as u64);
    }
    match result {
        Ok(done) => {
            let failed = !done.manifest.diagnostics.is_empty()
                && (done.manifest.left_snapshot.is_none()
                    || done.manifest.right_snapshot.is_none());
            bridge.session.run.last_run = Some(done.manifest.run_id.clone());
            bridge.session.run.last_result = Some(json!({
                "run_id": done.manifest.run_id,
                "status": done.manifest.status,
                "outcome": done.manifest.outcome,
                "exit_code": done.manifest.exit_code,
                "summary": done.summary_message,
                "total_diff_items": if failed { 0 } else { done.manifest.total_diff_items },
                "show_diffs": !failed && done.manifest.diffs_db_relative_path.is_some(),
                "failed_sides": done.manifest.diagnostics.iter().map(|d| d.side.clone()).collect::<Vec<_>>(),
                "unexecuted_steps": done.manifest.unexecuted_steps,
                "left_accepted": done.manifest.left_snapshot.is_some(),
                "right_accepted": done.manifest.right_snapshot.is_some(),
            }));
            bridge.session.run.recycle = "子进程已回收".into();
        }
        Err(fail) => {
            bridge.session.run.last_result = Some(json!({
                "status": "failed",
                "outcome": "error",
                "summary": fail.summary,
                "total_diff_items": 0,
                "show_diffs": false,
                "failed_sides": [],
            }));
            bridge.session.run.recycle = "子进程已回收".into();
        }
    }
    if bridge.session.run.close_pending {
        bridge.session.run.recycle = "取消后子进程已回收，可以关闭窗口".into();
    }
}

fn query_compare_status(bridge: &mut Bridge, params: &Value) -> Result<Value, String> {
    reject_paths(params, "运行状态不接受路径参数")?;
    refresh_latest_run(bridge)?;
    current_status(bridge)?.ok_or_else(|| "尚未开始运行".into())
}

fn cancel_compare(bridge: &mut Bridge, params: &Value) -> Result<Value, String> {
    reject_paths(params, "取消运行不接受路径参数")?;
    refresh_latest_run(bridge)?;
    let run_id = bridge.session.run.last_run.clone().ok_or("尚未开始运行")?;
    let root = bridge.session.opened()?.root().to_path_buf();
    let report = request_run_cancel(&root, &run_id).map_err(|e| e.to_string())?;
    bridge.session.run.recycle = if report.unchanged {
        "任务已结束，无需取消".into()
    } else {
        "已请求取消，正在回收子进程".into()
    };
    Ok(json!({
        "run_id": report.run_id,
        "accepted": report.accepted,
        "unchanged": report.unchanged,
        "status": report.status,
        "recycle": bridge.session.run.recycle,
    }))
}

fn switch_offline(bridge: &mut Bridge) -> Result<Value, String> {
    bridge.session.opened()?;
    Ok(json!({
        "mode": "snapshot_only",
        "hint": "请改走双快照入口，导入两份结果表后比对",
    }))
}

fn prepare_close(bridge: &mut Bridge) -> Result<Value, String> {
    refresh_latest_run(bridge)?;
    if bridge.jobs_active {
        bridge.session.run.close_pending = true;
        return Ok(json!({
            "allow": false,
            "active": true,
            "prompt": "活动任务尚未结束，可等待完成或取消",
            "recycle": bridge.session.run.recycle,
        }));
    }
    Ok(json!({
        "allow": true,
        "active": false,
        "recycle": if bridge.session.run.recycle.is_empty() { "没有活动任务" } else { &bridge.session.run.recycle },
    }))
}

fn confirm_close(bridge: &mut Bridge, params: &Value) -> Result<Value, String> {
    reject_paths(params, "关闭确认不接受路径参数")?;
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Params {
        action: String,
    }
    let parsed: Params = serde_json::from_value(params.clone()).map_err(|_| "无效关闭确认")?;
    match parsed.action.as_str() {
        "wait" => {
            bridge.session.run.close_pending = true;
            Ok(json!({
                "allow": !bridge.jobs_active,
                "action": "wait",
                "recycle": if bridge.jobs_active { "正在等待活动任务结束" } else { "任务已结束，可以关闭窗口" },
            }))
        }
        "cancel" => {
            if bridge.jobs_active {
                let _ = cancel_compare(bridge, &json!({}));
            }
            Ok(json!({
                "allow": !bridge.jobs_active,
                "action": "cancel",
                "recycle": bridge.session.run.recycle,
            }))
        }
        _ => Err("关闭确认只接受等待或取消".into()),
    }
}

fn refresh_latest_run(bridge: &mut Bridge) -> Result<(), String> {
    if bridge.session.run.last_run.is_some() {
        return Ok(());
    }
    if bridge.session.opened().is_err() {
        return Ok(());
    }
    let rows = bridge
        .session
        .history(&HistoryQueryFilter {
            include_archived: true,
            ..HistoryQueryFilter::default()
        })
        .unwrap_or_default();
    if let Some(latest) = rows.last() {
        if latest.baseline_label == "sample-a" || bridge.jobs_active {
            bridge.session.run.last_run = Some(latest.run_id.clone());
        }
    }
    Ok(())
}

fn current_status(bridge: &Bridge) -> Result<Option<Value>, String> {
    if let Some(result) = &bridge.session.run.last_result {
        return Ok(Some(result.clone()));
    }
    let Some(run_id) = &bridge.session.run.last_run else {
        return Ok(None);
    };
    let root = bridge.session.opened()?.root().to_path_buf();
    let report = query_run_status(&root, run_id).map_err(|e| e.to_string())?;
    Ok(Some(json!({
        "run_id": report.run_id,
        "status": report.status,
        "outcome": report.outcome,
        "terminal": report.terminal,
        "left_accepted": report.left_accepted,
        "right_accepted": report.right_accepted,
        "failed_sides": report.failed_sides,
        "unexecuted_steps": report.unexecuted_steps,
        "show_diffs": report.left_accepted && report.right_accepted,
        "total_diff_items": 0,
    })))
}

fn public_registration(registration: &Registration) -> Value {
    json!({
        "alias": registration.reference.alias,
        "revision": registration.reference.revision,
        "fingerprint": registration.reference.fingerprint,
        "executable_digest": registration.executable_digest,
        "dependencies_digest": registration.dependencies_digest,
        "supports_reset": registration.spec.supports_reset,
        "supports_trace": registration.spec.supports_trace,
        "build_id": registration.spec.build_id,
    })
}

pub fn mark_run_started(bridge: &mut Bridge) {
    bridge.jobs_active = true;
    bridge.session.run.started = Some(Instant::now());
    bridge.session.run.duration_ms = None;
    bridge.session.run.last_result = None;
    bridge.session.run.recycle = "运行中".into();
}

#[cfg(test)]
pub(crate) static ADAPTER_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub fn run_dual(
    req: DualImportCompareRequest,
) -> Result<
    datarepro_infra::compare_service::CompareRunResult,
    datarepro_infra::compare_service::CompareFailure,
> {
    run_dual_import_compare(&req)
}

impl Bridge {
    pub(crate) fn selection_path(&self, id: &str) -> Result<PathBuf, String> {
        self.selection.path(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::progress::Journal;
    use datarepro_core::contract::EnvelopeRequest;
    use std::sync::MutexGuard;

    struct Isolated {
        _guard: MutexGuard<'static, ()>,
        old: Option<std::ffi::OsString>,
        dir: PathBuf,
    }

    impl Isolated {
        fn new() -> Self {
            let guard = ADAPTER_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            let dir = std::env::temp_dir().join(format!("datarepro-reg-{}", uuid::Uuid::new_v4()));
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
                Some(value) => std::env::set_var("LOCALAPPDATA", value),
                None => std::env::remove_var("LOCALAPPDATA"),
            }
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    fn req(op: &str, params: Value) -> EnvelopeRequest {
        serde_json::from_value(json!({
            "operation": op, "protocol": 1, "request_id": "run", "params": params
        }))
        .unwrap()
    }

    fn exec(bridge: &mut Bridge, op: &str, params: Value) -> Result<Value, String> {
        bridge
            .execute(&req(op, params), None)
            .map(|response| response.data.unwrap())
    }

    #[test]
    fn run_center_rejects_paths_and_shows_fingerprints() {
        let _iso = Isolated::new();
        let mut bridge = Bridge::new(Journal::open(std::path::Path::new(":memory:")).unwrap());
        assert!(exec(&mut bridge, "start_run_trial", json!({"path": "C:/tmp"})).is_err());
        assert!(exec(
            &mut bridge,
            "register_adapter",
            json!({"executable": "C:/tmp/a.exe", "alias": "a", "build_id": "v1"})
        )
        .is_err());
        let trial = exec(&mut bridge, "start_run_trial", json!({})).unwrap();
        assert_eq!(trial["mode"], "dual_import");
        let center = exec(&mut bridge, "load_run_center", json!({})).unwrap();
        assert_eq!(center["left"]["reusable"], true);
        assert_eq!(center["right"]["reusable"], true);
        assert_eq!(center["left"]["supports_reset"], true);
        assert_eq!(center["right"]["supports_reset"], true);
        assert!(center["left"]["fingerprint"]
            .as_str()
            .unwrap()
            .starts_with("sha256:"));
        assert!(center["seed_digest"]
            .as_str()
            .unwrap()
            .starts_with("sha256:"));
        let checked = exec(&mut bridge, "check_run_adapters", json!({})).unwrap();
        assert_eq!(checked["reusable"], true);
        let offline = exec(&mut bridge, "switch_offline", json!({})).unwrap();
        assert_eq!(offline["mode"], "snapshot_only");
    }

    #[test]
    fn replaced_adapter_blocks_reuse() {
        let iso = Isolated::new();
        let mut bridge = Bridge::new(Journal::open(std::path::Path::new(":memory:")).unwrap());
        exec(&mut bridge, "start_run_trial", json!({})).unwrap();
        let original = find_sample_bin("datarepro-sample-adapter-a").unwrap();
        let copy = iso.dir.join("replaced-a.exe");
        fs::copy(&original, &copy).unwrap();
        let (artifact_id, _) = bridge.adapters.register(copy.clone()).unwrap();
        let registered = exec(
            &mut bridge,
            "register_adapter",
            json!({"artifact_id": artifact_id, "alias": "copy-a", "build_id": "v1", "supports_reset": true, "supports_trace": true}),
        )
        .unwrap();
        exec(
            &mut bridge,
            "bind_run_adapter",
            json!({
                "side": "left",
                "alias": registered["alias"],
                "revision": registered["revision"],
                "fingerprint": registered["fingerprint"],
            }),
        )
        .unwrap();
        fs::write(&copy, b"replaced-bytes").unwrap();
        let err = exec(&mut bridge, "check_run_adapters", json!({})).unwrap_err();
        assert!(err.contains("版本被替换"), "{err}");
        let center = exec(&mut bridge, "load_run_center", json!({})).unwrap();
        assert_eq!(center["left"]["reusable"], false);
        assert_eq!(center["left"]["block_reason"], "版本被替换，阻止复用");
    }

    #[test]
    fn dual_run_and_one_side_failure_hides_fake_diffs() {
        let iso = Isolated::new();
        let mut bridge = Bridge::new(Journal::open(std::path::Path::new(":memory:")).unwrap());
        exec(&mut bridge, "start_run_trial", json!({})).unwrap();
        let req_ok = prepare_dual_run(&mut bridge).unwrap();
        mark_run_started(&mut bridge);
        finish_dual_run(&mut bridge, run_dual(req_ok));
        let ok = exec(&mut bridge, "load_run_center", json!({})).unwrap();
        assert_eq!(ok["run"]["show_diffs"], true, "{ok}");
        assert!(ok["duration_ms"].as_u64().unwrap() > 0);
        assert_eq!(ok["recycle"], "子进程已回收");

        exec(&mut bridge, "start_run_trial", json!({})).unwrap();
        let right = find_sample_bin("datarepro-sample-adapter-b").unwrap();
        let right_copy = iso.dir.join("wrong-build-b.exe");
        fs::copy(&right, &right_copy).unwrap();
        let (artifact_id, _) = bridge.adapters.register(right_copy).unwrap();
        let registered = exec(
            &mut bridge,
            "register_adapter",
            json!({"artifact_id": artifact_id, "alias": "wrong-b", "build_id": "wrong-build", "supports_reset": true, "supports_trace": true}),
        )
        .unwrap();
        exec(
            &mut bridge,
            "bind_run_adapter",
            json!({
                "side": "right",
                "alias": registered["alias"],
                "revision": registered["revision"],
                "fingerprint": registered["fingerprint"],
            }),
        )
        .unwrap();
        let req_fail = prepare_dual_run(&mut bridge).unwrap();
        mark_run_started(&mut bridge);
        finish_dual_run(&mut bridge, run_dual(req_fail));
        let failed = exec(&mut bridge, "load_run_center", json!({})).unwrap();
        assert_eq!(failed["run"]["show_diffs"], false);
        assert_eq!(failed["run"]["total_diff_items"], 0);
        assert_eq!(failed["hide_fake_diffs"], true);
        assert!(failed["run"]["summary"]
            .as_str()
            .unwrap()
            .contains("未生成假缺失"));
    }

    #[test]
    fn close_with_active_task_can_wait_or_cancel_and_shows_recycle() {
        let _iso = Isolated::new();
        let mut bridge = Bridge::new(Journal::open(std::path::Path::new(":memory:")).unwrap());
        exec(&mut bridge, "start_run_trial", json!({})).unwrap();
        mark_run_started(&mut bridge);
        let prompt = exec(&mut bridge, "prepare_close", json!({})).unwrap();
        assert_eq!(prompt["allow"], false);
        assert_eq!(prompt["active"], true);
        let waited = exec(&mut bridge, "confirm_close", json!({"action": "wait"})).unwrap();
        assert_eq!(waited["action"], "wait");
        let cancelled = exec(&mut bridge, "confirm_close", json!({"action": "cancel"})).unwrap();
        assert_eq!(cancelled["action"], "cancel");
        bridge.jobs_active = false;
        bridge.session.run.recycle = "子进程已回收".into();
        let closed = exec(&mut bridge, "prepare_close", json!({})).unwrap();
        assert_eq!(closed["allow"], true);
        assert_eq!(closed["recycle"], "子进程已回收");
    }

    #[test]
    fn self_check_reports_reset_and_stability() {
        let _iso = Isolated::new();
        let mut bridge = Bridge::new(Journal::open(std::path::Path::new(":memory:")).unwrap());
        exec(&mut bridge, "start_run_trial", json!({})).unwrap();
        let report = exec(&mut bridge, "start_self_check", json!({"side": "left"})).unwrap();
        assert_eq!(report["reset_declared"], true);
        assert_eq!(report["stable"], true);
        assert_eq!(report["reduction_allowed"], true);
    }
}
