use crate::inspect::Selection;
use crate::progress::Journal;
use crate::project::{Dirs, Session};
use datarepro_app::CommandEnvelope;
use datarepro_core::project::ProjectMode;
use datarepro_core::{
    contract::{EnvelopeRequest, ErrorCategory, RunEventKind},
    ExitCode,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};
use tauri::ipc::Channel;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InspectParams {
    artifact_id: String,
    #[serde(default)]
    full_scan: bool,
    #[serde(default)]
    delimiter: Option<String>,
}

fn parse_delimiter(value: Option<&str>) -> Result<u8, String> {
    match value.unwrap_or(",") {
        "," => Ok(b','),
        ";" => Ok(b';'),
        "\t" | "tab" => Ok(b'\t'),
        "|" => Ok(b'|'),
        _ => Err("不支持的分隔符".into()),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RunRef {
    run_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateProject {
    dir_id: String,
    name: String,
    mode: ProjectMode,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OpenProject {
    dir_id: String,
    #[serde(default)]
    readonly: bool,
}

pub struct Bridge {
    pub db: Journal,
    listeners: HashMap<String, (String, Channel<Value>)>,
    pub(crate) selection: Selection,
    jobs: HashMap<String, Arc<AtomicBool>>,
    dirs: Dirs,
    pub(crate) session: Session,
    pub(crate) trial_root: std::path::PathBuf,
    pub(crate) adapters: crate::run_center::AdapterFiles,
    pub(crate) jobs_active: bool,
    pub(crate) workbench: crate::diff_workbench::WorkbenchState,
    pub(crate) reduce: crate::reduce_progress::ReduceRuntime,
    pub(crate) cases: crate::case_library::CaseLibraryState,
    pub(crate) reports: crate::report_export::ReportCenterState,
    pub(crate) sanitize: crate::sanitize_center::SanitizeCenterState,
}

impl Bridge {
    #[cfg(test)]
    pub fn new(db: Journal) -> Self {
        Self::with_trial_root(
            db,
            std::env::temp_dir().join(format!("datarepro-trial-{}", uuid::Uuid::new_v4())),
        )
    }
    pub fn with_trial_root(db: Journal, trial_root: std::path::PathBuf) -> Self {
        Self {
            db,
            listeners: HashMap::new(),
            selection: Selection::default(),
            jobs: HashMap::new(),
            dirs: Dirs::default(),
            session: Session::default(),
            trial_root,
            adapters: crate::run_center::AdapterFiles::default(),
            jobs_active: false,
            workbench: crate::diff_workbench::WorkbenchState::default(),
            reduce: crate::reduce_progress::ReduceRuntime::default(),
            cases: crate::case_library::CaseLibraryState::default(),
            reports: crate::report_export::ReportCenterState::default(),
            sanitize: crate::sanitize_center::SanitizeCenterState::default(),
        }
    }
    pub fn register_dir(&mut self, path: std::path::PathBuf) -> Result<String, String> {
        self.dirs.register(path)
    }
    pub(crate) fn resolve_dir(&self, id: &str) -> Result<std::path::PathBuf, String> {
        self.dirs.resolve(id)
    }
    pub fn register(&mut self, path: std::path::PathBuf) -> Result<String, String> {
        self.selection.register(path)
    }
    pub fn emit(
        &mut self,
        run: &str,
        kind: RunEventKind,
        stage: &str,
        exit: Option<i32>,
    ) -> Result<(), String> {
        let payload = exit.map_or(json!({}), |code| json!({"exit_code": code}));
        self.emit_with_payload(run, kind, stage, exit, payload)?;
        Ok(())
    }
    pub fn emit_with_payload(
        &mut self,
        run: &str,
        kind: RunEventKind,
        stage: &str,
        exit: Option<i32>,
        payload: Value,
    ) -> Result<datarepro_core::contract::RunEvent, String> {
        let terminal = kind == RunEventKind::Terminal;
        let event = self
            .db
            .append_with_payload(run, kind, stage, exit, payload)?;
        if let Some((id, channel)) = self.listeners.get(run) {
            let message = json!({"request_id":id,"event":event});
            if channel.send(message).is_err() || terminal {
                self.listeners.remove(run);
            }
        }
        Ok(event)
    }

    pub fn execute(
        &mut self,
        req: &EnvelopeRequest,
        channel: Option<Channel<Value>>,
    ) -> Result<CommandEnvelope, String> {
        if req.protocol.0.major != 1
            || req.request_id.trim().is_empty()
            || req.request_id.len() > 128
        {
            return Err("无效版本或请求标识".into());
        }
        match req.operation.as_str() {
            "engine_info" => {
                let channel = channel.ok_or("缺少通知通道")?;
                let run = format!("run_{}", uuid::Uuid::new_v4().simple());
                self.listeners
                    .insert(run.clone(), (req.request_id.clone(), channel));
                self.emit(&run, RunEventKind::Started, "start", None)?;
                let info = datarepro_app::engine_info();
                self.emit(
                    &run,
                    RunEventKind::Terminal,
                    "terminal",
                    Some(info.exit_code),
                )?;
                let mut response = CommandEnvelope::ok(
                    "engine_info",
                    "读取引擎信息",
                    &json!({"run_id":run,"engine":info.data}),
                );
                response.request_id.clone_from(&req.request_id);
                Ok(response)
            }
            "subscribe" | "status" => {
                let page = self.db.page(req)?;
                if req.operation == "subscribe" {
                    let channel = channel.ok_or("缺少通知通道")?;
                    let run = req.params["run_id"].as_str().ok_or("缺少运行标识")?;
                    if page.data.as_ref().is_some_and(|p| p["terminal"] == false) {
                        self.listeners
                            .insert(run.into(), (req.request_id.clone(), channel));
                    }
                }
                Ok(page)
            }
            "cancel" => {
                let run: RunRef =
                    serde_json::from_value(req.params.clone()).map_err(|_| "缺少运行标识")?;
                if let Some(flag) = self.jobs.get(&run.run_id) {
                    flag.store(true, Ordering::Relaxed);
                    if self.db.last_kind(&run.run_id)? != Some(RunEventKind::CancelRequested) {
                        self.emit(&run.run_id, RunEventKind::CancelRequested, "cancel", None)?;
                    }
                } else if self.db.last_kind(&run.run_id)?.is_none() {
                    return Err("未知运行".into());
                }
                let mut page = self.db.page(&EnvelopeRequest {
                    protocol: req.protocol,
                    request_id: req.request_id.clone(),
                    operation: "status".into(),
                    params: json!({"run_id": run.run_id, "after": 0, "limit": 100}),
                })?;
                page.command = "cancel".into();
                page.summary = "已处理取消请求".into();
                Ok(page)
            }
            "start_trial" => {
                if req.params.as_object().is_none_or(|p| !p.is_empty()) {
                    return Err("试用入口不接受路径参数".into());
                }
                let meta = self.session.start_trial(&self.trial_root)?;
                let mut response = CommandEnvelope::ok("start_trial", "已启动试用示例", &meta);
                response.request_id.clone_from(&req.request_id);
                Ok(response)
            }
            "create_project" => {
                let params: CreateProject =
                    serde_json::from_value(req.params.clone()).map_err(|_| "无效项目参数")?;
                let root = self.dirs.resolve(&params.dir_id)?;
                let meta = self.session.create(&root, &params.name, params.mode)?;
                let mut response = CommandEnvelope::ok("create_project", "已创建项目", &meta);
                response.request_id.clone_from(&req.request_id);
                Ok(response)
            }
            "open_project" => {
                let params: OpenProject =
                    serde_json::from_value(req.params.clone()).map_err(|_| "无效项目参数")?;
                let root = self.dirs.resolve(&params.dir_id)?;
                let meta = self.session.open(&root, params.readonly)?;
                let mut response = CommandEnvelope::ok("open_project", "已打开项目", &meta);
                response.request_id.clone_from(&req.request_id);
                Ok(response)
            }
            "project_status" => {
                if req.params.as_object().is_none_or(|p| !p.is_empty()) {
                    return Err("项目状态不接受额外参数".into());
                }
                let data = self
                    .session
                    .snapshot()?
                    .unwrap_or_else(|| json!({"opened": false}));
                let mut response = CommandEnvelope::ok("project_status", "已读取项目状态", &data);
                response.request_id.clone_from(&req.request_id);
                Ok(response)
            }
            "query_history" => {
                let filter: datarepro_infra::history_store::HistoryQueryFilter =
                    serde_json::from_value(req.params.clone()).map_err(|_| "无效历史筛选")?;
                let data = self.session.history(&filter)?;
                let mut response = CommandEnvelope::ok("query_history", "已读取历史", &data);
                response.request_id.clone_from(&req.request_id);
                Ok(response)
            }
            "clone_run" => {
                let run: RunRef =
                    serde_json::from_value(req.params.clone()).map_err(|_| "缺少运行标识")?;
                let data = self.session.clone_run(&run.run_id, "从历史复制")?;
                let mut response = CommandEnvelope::ok("clone_run", "已复制运行草稿", &data);
                response.request_id.clone_from(&req.request_id);
                Ok(response)
            }
            "rebind_input" => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Rebind {
                    input_id: String,
                    artifact_id: String,
                }
                let params: Rebind =
                    serde_json::from_value(req.params.clone()).map_err(|_| "无效重选参数")?;
                let path = self.selection.path(&params.artifact_id)?;
                let data = self.session.rebind_input(&params.input_id, &path)?;
                let mut response = CommandEnvelope::ok("rebind_input", "已重新绑定附件", &data);
                response.request_id.clone_from(&req.request_id);
                Ok(response)
            }
            "preview_cleanup" => {
                let action: datarepro_infra::history_store::CleanupAction =
                    serde_json::from_value(req.params.clone()).map_err(|_| "无效清理预览")?;
                let data = self.session.preview_cleanup(&action)?;
                let mut response = CommandEnvelope::ok("preview_cleanup", "已生成清理预览", &data);
                response.request_id.clone_from(&req.request_id);
                Ok(response)
            }
            "archive_run" => {
                let run: RunRef =
                    serde_json::from_value(req.params.clone()).map_err(|_| "缺少运行标识")?;
                self.session.archive_run(&run.run_id)?;
                let mut response = CommandEnvelope::ok(
                    "archive_run",
                    "已归档运行",
                    &json!({"run_id": run.run_id}),
                );
                response.request_id.clone_from(&req.request_id);
                Ok(response)
            }
            "register_trial_input" => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct TrialSide {
                    side: String,
                }
                let params: TrialSide =
                    serde_json::from_value(req.params.clone()).map_err(|_| "无效试用输入")?;
                let path = self.session.trial_input_path(&params.side)?;
                let file_name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .ok_or("无法读取试用文件名")?
                    .to_string();
                let artifact_id = self.selection.register(path)?;
                let mut response = CommandEnvelope::ok(
                    "register_trial_input",
                    "已登记试用输入",
                    &json!({"artifact_id": artifact_id, "file_name": file_name}),
                );
                response.request_id.clone_from(&req.request_id);
                Ok(response)
            }
            "inspect_result" => {
                let run: RunRef =
                    serde_json::from_value(req.params.clone()).map_err(|_| "缺少运行标识")?;
                let data = self.db.load_result(&run.run_id)?;
                let mut response = CommandEnvelope::ok("inspect_result", "已读取检查结果", &data);
                response.request_id.clone_from(&req.request_id);
                Ok(response)
            }
            "load_rule_editor" => {
                if req.params.as_object().is_none_or(|p| !p.is_empty()) {
                    return Err("规则编辑不接受路径参数".into());
                }
                let data = self.session.load_rule_editor()?;
                let mut response = CommandEnvelope::ok("load_rule_editor", "已读取规则草稿", &data);
                response.request_id.clone_from(&req.request_id);
                Ok(response)
            }
            "save_rule_draft" => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct SaveDraft {
                    #[serde(default)]
                    draft_id: Option<String>,
                    name: String,
                    config_json: String,
                    edit_reason: String,
                    #[serde(default)]
                    base_profile_id: Option<String>,
                    #[serde(default)]
                    base_revision: Option<u32>,
                }
                let params: SaveDraft =
                    serde_json::from_value(req.params.clone()).map_err(|_| "无效规则草稿")?;
                let data = self.session.save_rule_draft(
                    params.draft_id.as_deref(),
                    &params.name,
                    &params.config_json,
                    &params.edit_reason,
                    params.base_profile_id.as_deref(),
                    params.base_revision,
                )?;
                let mut response = CommandEnvelope::ok("save_rule_draft", "已保存规则草稿", &data);
                response.request_id.clone_from(&req.request_id);
                Ok(response)
            }
            "compile_rule_draft" => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct CompileDraft {
                    config_json: String,
                }
                let params: CompileDraft =
                    serde_json::from_value(req.params.clone()).map_err(|_| "无效规则编译参数")?;
                let data = self.session.compile_rule_draft(&params.config_json)?;
                let mut response =
                    CommandEnvelope::ok("compile_rule_draft", "已编译规则草稿", &data);
                response.request_id.clone_from(&req.request_id);
                Ok(response)
            }
            "preview_rule_impact" => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct PreviewImpact {
                    artifact_id: String,
                    config_json: String,
                    #[serde(default)]
                    full_scan: bool,
                }
                let params: PreviewImpact =
                    serde_json::from_value(req.params.clone()).map_err(|_| "无效规则预演参数")?;
                let path = self.selection.path(&params.artifact_id)?;
                let data = self.session.preview_rule_impact(
                    &path,
                    &params.config_json,
                    params.full_scan,
                )?;
                let mut response =
                    CommandEnvelope::ok("preview_rule_impact", "已生成规则影响预览", &data);
                response.request_id.clone_from(&req.request_id);
                Ok(response)
            }
            "freeze_rule_revision" => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct FreezeDraft {
                    draft_id: String,
                }
                let params: FreezeDraft =
                    serde_json::from_value(req.params.clone()).map_err(|_| "缺少草稿标识")?;
                let data = self.session.freeze_rule_revision(&params.draft_id)?;
                let mut response =
                    CommandEnvelope::ok("freeze_rule_revision", "已保存新修订", &data);
                response.request_id.clone_from(&req.request_id);
                Ok(response)
            }
            "get_rule_revision" => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct RevisionRef {
                    profile_id: String,
                    revision: u32,
                }
                let params: RevisionRef =
                    serde_json::from_value(req.params.clone()).map_err(|_| "无效修订标识")?;
                let data = self
                    .session
                    .get_rule_revision(&params.profile_id, params.revision)?;
                let mut response =
                    CommandEnvelope::ok("get_rule_revision", "已读取规则修订", &data);
                response.request_id.clone_from(&req.request_id);
                Ok(response)
            }
            "register_adapter"
            | "bind_run_adapter"
            | "bind_run_input"
            | "bind_run_seed"
            | "start_run_trial"
            | "load_run_center"
            | "check_run_adapters"
            | "start_self_check"
            | "query_compare_status"
            | "cancel_compare"
            | "switch_offline"
            | "prepare_close"
            | "confirm_close" => {
                let data = crate::run_center::handle(self, req.operation.as_str(), &req.params)?;
                let mut response =
                    CommandEnvelope::ok(req.operation.clone(), "已处理运行中心请求", &data);
                response.request_id.clone_from(&req.request_id);
                Ok(response)
            }
            "start_diff_trial"
            | "start_snapshot_diff_trial"
            | "start_ambiguous_diff_trial"
            | "load_diff_workbench"
            | "select_diff"
            | "preview_diff_target"
            | "load_diff_evidence"
            | "start_replay" => {
                let data =
                    crate::diff_workbench::handle(self, req.operation.as_str(), &req.params)?;
                let mut response =
                    CommandEnvelope::ok(req.operation.clone(), "已处理差异工作台请求", &data);
                response.request_id.clone_from(&req.request_id);
                Ok(response)
            }
            "load_reduce_progress"
            | "cancel_reduce"
            | "open_reduce_sample"
            | "list_reduce_runs"
            | "reopen_reduce_run"
            | "resume_reduce_from_checkpoint" => {
                let data =
                    crate::reduce_progress::handle(self, req.operation.as_str(), &req.params)?;
                let mut response =
                    CommandEnvelope::ok(req.operation.clone(), "已处理约简进度请求", &data);
                response.request_id.clone_from(&req.request_id);
                Ok(response)
            }
            "start_case_trial"
            | "load_case_library"
            | "save_verified_case"
            | "bind_case_original"
            | "register_case_candidate"
            | "verify_case" => {
                let data = crate::case_library::handle(self, req.operation.as_str(), &req.params)?;
                let mut response =
                    CommandEnvelope::ok(req.operation.clone(), "已处理案例与修复验证请求", &data);
                response.request_id.clone_from(&req.request_id);
                Ok(response)
            }
            "load_report_center"
            | "export_report"
            | "open_local_report_summary"
            | "simulate_missing_artifact" => {
                let data = crate::report_export::handle(self, req.operation.as_str(), &req.params)?;
                let mut response =
                    CommandEnvelope::ok(req.operation.clone(), "已处理历史报告与导出请求", &data);
                response.request_id.clone_from(&req.request_id);
                Ok(response)
            }
            "load_sanitize_center"
            | "preview_sanitize_selection"
            | "export_sanitized_copy"
            | "toggle_share_extension" => {
                let data =
                    crate::sanitize_center::handle(self, req.operation.as_str(), &req.params)?;
                let mut response = CommandEnvelope::ok(
                    req.operation.clone(),
                    "已处理脱敏副本与分享增强请求",
                    &data,
                );
                response.request_id.clone_from(&req.request_id);
                Ok(response)
            }
            _ => Err("未登记的桌面操作".into()),
        }
    }

    pub fn start_inspect(
        shared: &Arc<Mutex<Self>>,
        req: &EnvelopeRequest,
        channel: Channel<Value>,
    ) -> Result<CommandEnvelope, String> {
        if req.protocol.0.major != 1
            || req.request_id.trim().is_empty()
            || req.request_id.len() > 128
        {
            return Err("无效版本或请求标识".into());
        }
        let params: InspectParams =
            serde_json::from_value(req.params.clone()).map_err(|_| "无效检查参数")?;
        let delimiter = parse_delimiter(params.delimiter.as_deref())?;
        let (run, inspect_req, cancel) = {
            let mut bridge = shared.lock().map_err(|_| "进度存储不可用")?;
            let inspect_req = bridge.selection.request_with_delimiter(
                &params.artifact_id,
                params.full_scan,
                delimiter,
            )?;
            let run = format!("run_{}", uuid::Uuid::new_v4().simple());
            bridge
                .listeners
                .insert(run.clone(), (req.request_id.clone(), channel));
            bridge.emit(&run, RunEventKind::Started, "start", None)?;
            let cancel = Arc::new(AtomicBool::new(false));
            bridge.jobs.insert(run.clone(), Arc::clone(&cancel));
            (run, inspect_req, cancel)
        };
        let worker = Arc::clone(shared);
        let run_id = run.clone();
        std::thread::spawn(move || {
            let outcome = crate::inspect::inspect(&inspect_req, Some(&cancel));
            if let Ok(mut bridge) = worker.lock() {
                let cancelled = cancel.load(Ordering::Relaxed)
                    || matches!(
                        &outcome,
                        Err(fail) if fail.exit_code == ExitCode::Incomplete
                    );
                if cancelled {
                    if bridge.db.last_kind(&run_id).ok().flatten()
                        != Some(RunEventKind::CancelRequested)
                    {
                        let _ = bridge.emit(&run_id, RunEventKind::CancelRequested, "cancel", None);
                    }
                    let _ = bridge.emit(
                        &run_id,
                        RunEventKind::Terminal,
                        "cancelled",
                        Some(ExitCode::Incomplete.as_i32()),
                    );
                } else {
                    match outcome {
                        Ok(report) => {
                            let saved = bridge
                                .db
                                .save_result(&run_id, &crate::inspect::summary(&report))
                                .and_then(|_| {
                                    bridge.emit(
                                        &run_id,
                                        RunEventKind::PreflightDone,
                                        "inspected",
                                        None,
                                    )?;
                                    bridge.emit(
                                        &run_id,
                                        RunEventKind::Terminal,
                                        "terminal",
                                        Some(0),
                                    )
                                });
                            if saved.is_err() {
                                let _ = bridge.emit(
                                    &run_id,
                                    RunEventKind::Terminal,
                                    "failed",
                                    Some(ExitCode::ExecutionError.as_i32()),
                                );
                            }
                        }
                        Err(fail) => {
                            let _ = bridge
                                .db
                                .save_result(&run_id, &crate::inspect::failure_summary(&fail));
                            let _ = bridge.emit(
                                &run_id,
                                RunEventKind::Terminal,
                                "failed",
                                Some(fail.exit_code.as_i32()),
                            );
                        }
                    }
                }
                bridge.jobs.remove(&run_id);
            }
        });
        let mut response = CommandEnvelope::ok("inspect", "已开始检查", &json!({"run_id": run}));
        response.request_id.clone_from(&req.request_id);
        Ok(response)
    }

    pub fn start_dual_run(
        shared: &Arc<Mutex<Self>>,
        req: &EnvelopeRequest,
        channel: Channel<Value>,
    ) -> Result<CommandEnvelope, String> {
        if req.protocol.0.major != 1
            || req.request_id.trim().is_empty()
            || req.request_id.len() > 128
        {
            return Err("无效版本或请求标识".into());
        }
        if req.params.as_object().is_none_or(|p| {
            p.keys()
                .any(|key| matches!(key.as_str(), "path" | "executable" | "seed" | "input"))
        }) {
            return Err("双导入运行不接受路径参数".into());
        }
        let (run, compare_req) = {
            let mut bridge = shared.lock().map_err(|_| "进度存储不可用")?;
            let compare_req = crate::run_center::prepare_dual_run(&mut bridge)?;
            crate::run_center::mark_run_started(&mut bridge);
            let run = format!("run_{}", uuid::Uuid::new_v4().simple());
            bridge
                .listeners
                .insert(run.clone(), (req.request_id.clone(), channel));
            bridge.emit(&run, RunEventKind::Started, "start", None)?;
            (run, compare_req)
        };
        let worker = Arc::clone(shared);
        let run_id = run.clone();
        std::thread::spawn(move || {
            let outcome = crate::run_center::run_dual(compare_req);
            if let Ok(mut bridge) = worker.lock() {
                let exit = match &outcome {
                    Ok(done) => done.manifest.exit_code,
                    Err(fail) => fail.exit_code.as_i32(),
                };
                crate::run_center::finish_dual_run(&mut bridge, outcome);
                let _ = bridge.emit(&run_id, RunEventKind::Terminal, "terminal", Some(exit));
            }
        });
        let mut response =
            CommandEnvelope::ok("start_dual_run", "已开始双导入", &json!({"run_id": run}));
        response.request_id.clone_from(&req.request_id);
        Ok(response)
    }

    pub fn start_reduce(
        shared: &Arc<Mutex<Self>>,
        req: &EnvelopeRequest,
        channel: Channel<Value>,
    ) -> Result<CommandEnvelope, String> {
        if req.protocol.0.major != 1
            || req.request_id.trim().is_empty()
            || req.request_id.len() > 128
        {
            return Err("无效版本或请求标识".into());
        }
        let prepared = {
            let mut bridge = shared.lock().map_err(|_| "进度存储不可用")?;
            let prepared = crate::reduce_progress::prepare_reduce(&mut bridge, &req.params)?;
            bridge
                .listeners
                .insert(prepared.run_id.clone(), (req.request_id.clone(), channel));
            let event = bridge.emit_with_payload(
                &prepared.run_id,
                RunEventKind::Started,
                "start",
                None,
                json!({
                    "parent_run_id": prepared.parent_run_id,
                    "original_rows": prepared.original_rows.len(),
                    "max_candidates": prepared.budget.max_candidates,
                    "total_budget_ms": prepared.budget.total_budget_ms,
                }),
            )?;
            let _ = datarepro_infra::reduce_recover::append_event(
                &prepared.work_dir.join("events.jsonl"),
                &event,
            );
            if let Some(list) = bridge.reduce.events.get_mut(&prepared.run_id) {
                list.push(event.clone());
            }
            if let Some(state) = bridge.reduce.runs.get_mut(&prepared.run_id) {
                state.last_seq = event.seq;
            }
            prepared
        };
        let run_id = prepared.run_id.clone();
        let worker = Arc::clone(shared);
        std::thread::spawn(move || {
            crate::reduce_progress::execute_reduce_worker(worker, prepared);
        });
        let mut response =
            CommandEnvelope::ok("start_reduce", "已启动约简", &json!({"run_id": run_id}));
        response.request_id.clone_from(&req.request_id);
        Ok(response)
    }
}

fn pick_project_dir(
    shared: &Arc<Mutex<Bridge>>,
    req: &EnvelopeRequest,
) -> Result<CommandEnvelope, String> {
    if req.protocol.0.major != 1 || req.request_id.trim().is_empty() || req.request_id.len() > 128 {
        return Err("无效版本或请求标识".into());
    }
    if req.params.as_object().is_none_or(|p| !p.is_empty()) {
        return Err("选择目录不接受路径参数".into());
    }
    let path = rfd::FileDialog::new()
        .pick_folder()
        .ok_or_else(|| "未选择目录".to_string())?;
    let dir_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("无法读取所选目录名")?
        .to_string();
    let dir_id = shared
        .lock()
        .map_err(|_| "进度存储不可用")?
        .register_dir(path)?;
    let mut response = CommandEnvelope::ok(
        "pick_project_dir",
        "已登记所选目录",
        &json!({"dir_id": dir_id, "dir_name": dir_name}),
    );
    response.request_id.clone_from(&req.request_id);
    Ok(response)
}

fn pick_adapter(
    shared: &Arc<Mutex<Bridge>>,
    req: &EnvelopeRequest,
    seed: bool,
) -> Result<CommandEnvelope, String> {
    if req.protocol.0.major != 1 || req.request_id.trim().is_empty() || req.request_id.len() > 128 {
        return Err("无效版本或请求标识".into());
    }
    if req.params.as_object().is_none_or(|p| !p.is_empty()) {
        return Err("选择程序不接受路径参数".into());
    }
    let path = if seed {
        rfd::FileDialog::new()
            .pick_file()
            .ok_or_else(|| "未选择种子".to_string())?
    } else {
        crate::run_center::pick_adapter_file()?
    };
    let (artifact_id, file_name) = shared
        .lock()
        .map_err(|_| "进度存储不可用")?
        .adapters
        .register(path)?;
    let operation = if seed { "pick_seed" } else { "pick_adapter" };
    let mut response = CommandEnvelope::ok(
        operation,
        "已登记所选文件",
        &json!({"artifact_id": artifact_id, "file_name": file_name}),
    );
    response.request_id.clone_from(&req.request_id);
    Ok(response)
}

fn pick_input(
    shared: &Arc<Mutex<Bridge>>,
    req: &EnvelopeRequest,
) -> Result<CommandEnvelope, String> {
    if req.protocol.0.major != 1 || req.request_id.trim().is_empty() || req.request_id.len() > 128 {
        return Err("无效版本或请求标识".into());
    }
    if req.params.as_object().is_none_or(|p| !p.is_empty()) {
        return Err("选择文件不接受路径参数".into());
    }
    let path = crate::inspect::pick_file()?;
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("无法读取所选文件名")?
        .to_string();
    let artifact_id = shared
        .lock()
        .map_err(|_| "进度存储不可用")?
        .register(path)?;
    let mut response = CommandEnvelope::ok(
        "pick_input",
        "已登记所选文件",
        &json!({"artifact_id": artifact_id, "file_name": file_name}),
    );
    response.request_id.clone_from(&req.request_id);
    Ok(response)
}

#[tauri::command]
pub fn dispatch(
    req: EnvelopeRequest,
    channel: Channel<Value>,
    state: tauri::State<'_, Arc<Mutex<Bridge>>>,
) -> CommandEnvelope {
    let shared = Arc::clone(state.inner());
    let result = if req.operation == "inspect" {
        Bridge::start_inspect(&shared, &req, channel)
    } else if req.operation == "start_dual_run" {
        Bridge::start_dual_run(&shared, &req, channel)
    } else if req.operation == "start_reduce" {
        Bridge::start_reduce(&shared, &req, channel)
    } else if req.operation == "pick_input" {
        pick_input(&shared, &req)
    } else if req.operation == "pick_adapter" {
        pick_adapter(&shared, &req, false)
    } else if req.operation == "pick_seed" {
        pick_adapter(&shared, &req, true)
    } else if req.operation == "pick_project_dir" {
        pick_project_dir(&shared, &req)
    } else {
        shared
            .lock()
            .map_err(|_| "进度存储不可用".into())
            .and_then(|mut b| b.execute(&req, Some(channel)))
    };
    result.unwrap_or_else(|message| {
        let mut response = CommandEnvelope::err(
            req.operation,
            ExitCode::InvalidInput,
            ErrorCategory::InvalidInput,
            message,
            None,
            false,
        );
        response.request_id = req.request_id;
        response
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tauri::ipc::InvokeResponseBody;
    #[test]
    fn reconnect_replays_then_receives_terminal() {
        let mut b = Bridge::new(Journal::open(std::path::Path::new(":memory:")).unwrap());
        let (tx, rx) = std::sync::mpsc::channel();
        let channel = Channel::new(move |body| {
            if let InvokeResponseBody::Json(text) = body {
                tx.send(serde_json::from_str::<Value>(&text).unwrap())
                    .unwrap();
            }
            Ok(())
        });
        let req = |op: &str, id: &str| {
            serde_json::from_value::<EnvelopeRequest>(json!({"operation":op,"protocol":1,"request_id":id,"params":{"run_id":"a","after":0,"limit":10}})).unwrap()
        };
        let info = b
            .execute(&req("engine_info", "first"), Some(channel.clone()))
            .unwrap();
        let start = rx.try_recv().unwrap();
        let end = rx.try_recv().unwrap();
        assert_eq!(start["request_id"], info.request_id);
        assert_eq!(end["event"]["run_id"], info.data.unwrap()["run_id"]);
        b.emit("a", RunEventKind::Started, "start", None).unwrap();
        let page = b
            .execute(&req("subscribe", "second"), Some(channel))
            .unwrap();
        assert_eq!(page.data.unwrap()["events"][0]["seq"], 1);
        b.emit("a", RunEventKind::Terminal, "failed", Some(3))
            .unwrap();
        let msg = rx.try_recv().unwrap();
        assert_eq!(msg["request_id"], "second");
        assert_eq!(msg["event"]["payload"]["exit_code"], 3);
        assert!(b.listeners.is_empty());
        assert!(b.execute(&req("exec", "bad"), None).is_err());
    }

    #[test]
    fn dropped_channel_preserves_incomplete_and_failed_status() {
        let mut b = Bridge::new(Journal::open(std::path::Path::new(":memory:")).unwrap());
        let request = |op: &str| {
            serde_json::from_value::<EnvelopeRequest>(json!({
                "operation":op, "protocol":1, "request_id":"watch",
                "params":{"run_id":"interrupted","after":1,"limit":10}
            }))
            .unwrap()
        };
        b.emit("interrupted", RunEventKind::Started, "start", None)
            .unwrap();
        let broken =
            Channel::new(|_| Err(std::io::Error::from(std::io::ErrorKind::BrokenPipe).into()));
        b.execute(&request("subscribe"), Some(broken)).unwrap();
        b.emit("interrupted", RunEventKind::PreflightDone, "checked", None)
            .unwrap();
        assert!(b.listeners.is_empty());
        let page = b.execute(&request("status"), None).unwrap().data.unwrap();
        assert_eq!(page["terminal"], false);
        assert_eq!(page["events"][0]["seq"], 2);
        b.emit("interrupted", RunEventKind::Terminal, "failed", Some(3))
            .unwrap();
        let page = b.execute(&request("status"), None).unwrap().data.unwrap();
        assert_eq!(page["events"][1]["payload"]["exit_code"], 3);
    }

    fn dummy_channel() -> Channel<Value> {
        Channel::new(|_| Ok(()))
    }

    fn wait_terminal(shared: &Arc<Mutex<Bridge>>, run: &str) -> Value {
        for _ in 0..200 {
            let page = shared
                .lock()
                .unwrap()
                .execute(
                    &serde_json::from_value(json!({
                        "operation":"status","protocol":1,"request_id":"wait",
                        "params":{"run_id":run,"after":0,"limit":10}
                    }))
                    .unwrap(),
                    None,
                )
                .unwrap()
                .data
                .unwrap();
            if page["terminal"] == true {
                return page;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        panic!("检查未在时限内结束");
    }

    #[test]
    fn background_inspect_uses_selected_artifact_and_rejects_paths() {
        let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/synthetic/s0/s0_left.csv");
        let shared = Arc::new(Mutex::new(Bridge::new(
            Journal::open(std::path::Path::new(":memory:")).unwrap(),
        )));
        let inspect = |params: Value| {
            serde_json::from_value::<EnvelopeRequest>(json!({
                "operation":"inspect","protocol":1,"request_id":"inspect-1","params":params
            }))
            .unwrap()
        };
        assert!(Bridge::start_inspect(
            &shared,
            &inspect(json!({"artifact_id": path.to_string_lossy(), "full_scan": true})),
            dummy_channel()
        )
        .is_err());
        assert!(Bridge::start_inspect(
            &shared,
            &inspect(json!({"path": path.to_string_lossy(), "full_scan": true})),
            dummy_channel()
        )
        .is_err());
        let id = shared.lock().unwrap().register(path).unwrap();
        let started = Bridge::start_inspect(
            &shared,
            &inspect(json!({"artifact_id": id, "full_scan": true})),
            dummy_channel(),
        )
        .unwrap();
        let run = started.data.unwrap()["run_id"]
            .as_str()
            .unwrap()
            .to_string();
        let page = wait_terminal(&shared, &run);
        assert_eq!(
            page["events"].as_array().unwrap().last().unwrap()["payload"]["exit_code"],
            0
        );
        let result = shared
            .lock()
            .unwrap()
            .execute(
                &serde_json::from_value(json!({
                    "operation":"inspect_result","protocol":1,"request_id":"read",
                    "params":{"run_id": run}
                }))
                .unwrap(),
                None,
            )
            .unwrap()
            .data
            .unwrap();
        assert_eq!(result["scanned_rows"], 10);
        assert_eq!(result["column_count"], 6);
        assert!(shared
            .lock()
            .unwrap()
            .execute(
                &serde_json::from_value::<EnvelopeRequest>(json!({
                    "operation":"exec","protocol":1,"request_id":"bad","params":{}
                }))
                .unwrap(),
                None
            )
            .is_err());
    }

    #[test]
    fn reopen_reads_inspect_history_without_restarting() {
        let db_path = std::env::temp_dir().join(format!("{}.sqlite", uuid::Uuid::new_v4()));
        let csv = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/synthetic/s0/s0_left.csv");
        let run = {
            let shared = Arc::new(Mutex::new(Bridge::new(Journal::open(&db_path).unwrap())));
            let id = shared.lock().unwrap().register(csv).unwrap();
            let started = Bridge::start_inspect(
                &shared,
                &serde_json::from_value(json!({
                    "operation":"inspect","protocol":1,"request_id":"inspect-2",
                    "params":{"artifact_id": id, "full_scan": true}
                }))
                .unwrap(),
                dummy_channel(),
            )
            .unwrap();
            let run = started.data.unwrap()["run_id"]
                .as_str()
                .unwrap()
                .to_string();
            wait_terminal(&shared, &run);
            run
        };
        let shared = Arc::new(Mutex::new(Bridge::new(Journal::open(&db_path).unwrap())));
        let result = shared
            .lock()
            .unwrap()
            .execute(
                &serde_json::from_value(json!({
                    "operation":"inspect_result","protocol":1,"request_id":"history",
                    "params":{"run_id": run}
                }))
                .unwrap(),
                None,
            )
            .unwrap()
            .data
            .unwrap();
        assert_eq!(result["scanned_rows"], 10);
        let page = shared
            .lock()
            .unwrap()
            .execute(
                &serde_json::from_value(json!({
                    "operation":"status","protocol":1,"request_id":"history-status",
                    "params":{"run_id": run, "after": 0, "limit": 10}
                }))
                .unwrap(),
                None,
            )
            .unwrap()
            .data
            .unwrap();
        assert_eq!(page["terminal"], true);
        assert_eq!(page["last_seq"], 3);
        drop(shared);
        std::fs::remove_file(db_path).unwrap();
    }

    #[test]
    fn cancel_releases_inspect_and_keeps_finished_run() {
        let path = std::env::temp_dir().join(format!("{}.csv", uuid::Uuid::new_v4()));
        let mut body = String::from("id,name\n");
        for i in 0..200_000 {
            body.push_str(&format!("{i},item{i}\n"));
        }
        std::fs::write(&path, body).unwrap();
        let shared = Arc::new(Mutex::new(Bridge::new(
            Journal::open(std::path::Path::new(":memory:")).unwrap(),
        )));
        let id = shared.lock().unwrap().register(path.clone()).unwrap();
        let started = Bridge::start_inspect(
            &shared,
            &serde_json::from_value(json!({
                "operation":"inspect","protocol":1,"request_id":"inspect-cancel",
                "params":{"artifact_id": id, "full_scan": true}
            }))
            .unwrap(),
            dummy_channel(),
        )
        .unwrap();
        let run = started.data.unwrap()["run_id"]
            .as_str()
            .unwrap()
            .to_string();
        shared
            .lock()
            .unwrap()
            .execute(
                &serde_json::from_value(json!({
                    "operation":"cancel","protocol":1,"request_id":"cancel-1",
                    "params":{"run_id": run}
                }))
                .unwrap(),
                None,
            )
            .unwrap();
        let page = wait_terminal(&shared, &run);
        assert_eq!(
            page["events"].as_array().unwrap().last().unwrap()["payload"]["exit_code"],
            4
        );
        assert!(shared
            .lock()
            .unwrap()
            .execute(
                &serde_json::from_value::<EnvelopeRequest>(json!({
                    "operation":"inspect_result","protocol":1,"request_id":"cancel-result",
                    "params":{"run_id": run}
                }))
                .unwrap(),
                None
            )
            .is_err());
        let again = shared
            .lock()
            .unwrap()
            .execute(
                &serde_json::from_value(json!({
                    "operation":"cancel","protocol":1,"request_id":"cancel-2",
                    "params":{"run_id": run}
                }))
                .unwrap(),
                None,
            )
            .unwrap();
        assert_eq!(again.command, "cancel");
        assert_eq!(again.data.unwrap()["terminal"], true);
        std::fs::remove_file(&path).unwrap();

        let csv = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/synthetic/s0/s0_left.csv");
        let id = shared.lock().unwrap().register(csv).unwrap();
        let started = Bridge::start_inspect(
            &shared,
            &serde_json::from_value(json!({
                "operation":"inspect","protocol":1,"request_id":"inspect-keep",
                "params":{"artifact_id": id, "full_scan": true}
            }))
            .unwrap(),
            dummy_channel(),
        )
        .unwrap();
        let run = started.data.unwrap()["run_id"]
            .as_str()
            .unwrap()
            .to_string();
        wait_terminal(&shared, &run);
        let kept = shared
            .lock()
            .unwrap()
            .execute(
                &serde_json::from_value(json!({
                    "operation":"cancel","protocol":1,"request_id":"cancel-done",
                    "params":{"run_id": run}
                }))
                .unwrap(),
                None,
            )
            .unwrap()
            .data
            .unwrap();
        assert_eq!(
            kept["events"].as_array().unwrap().last().unwrap()["payload"]["exit_code"],
            0
        );
    }

    #[test]
    fn interrupted_inspect_stays_incomplete_after_reopen() {
        let db_path = std::env::temp_dir().join(format!("{}.sqlite", uuid::Uuid::new_v4()));
        {
            let db = Journal::open(&db_path).unwrap();
            db.append("run_interrupted", RunEventKind::Started, "start", None)
                .unwrap();
        }
        let shared = Arc::new(Mutex::new(Bridge::new(Journal::open(&db_path).unwrap())));
        let page = shared
            .lock()
            .unwrap()
            .execute(
                &serde_json::from_value(json!({
                    "operation":"status","protocol":1,"request_id":"recover",
                    "params":{"run_id":"run_interrupted","after":0,"limit":10}
                }))
                .unwrap(),
                None,
            )
            .unwrap()
            .data
            .unwrap();
        assert_eq!(page["terminal"], false);
        assert_eq!(page["last_seq"], 1);
        assert!(shared
            .lock()
            .unwrap()
            .execute(
                &serde_json::from_value::<EnvelopeRequest>(json!({
                    "operation":"inspect_result","protocol":1,"request_id":"recover-result",
                    "params":{"run_id":"run_interrupted"}
                }))
                .unwrap(),
                None
            )
            .is_err());
        let again = shared
            .lock()
            .unwrap()
            .execute(
                &serde_json::from_value(json!({
                    "operation":"status","protocol":1,"request_id":"recover-again",
                    "params":{"run_id":"run_interrupted","after":0,"limit":10}
                }))
                .unwrap(),
                None,
            )
            .unwrap()
            .data
            .unwrap();
        assert_eq!(again["last_seq"], 1);
        drop(shared);
        std::fs::remove_file(db_path).unwrap();
    }

    #[test]
    fn trial_and_readonly_project_commands_reject_paths_and_writes() {
        let mut bridge = Bridge::new(Journal::open(std::path::Path::new(":memory:")).unwrap());
        let req = |op: &str, params: Value| {
            serde_json::from_value::<EnvelopeRequest>(json!({
                "operation": op, "protocol": 1, "request_id": "prj", "params": params
            }))
            .unwrap()
        };
        assert!(bridge
            .execute(&req("start_trial", json!({"path": "C:/tmp"})), None)
            .is_err());
        let trial = bridge
            .execute(&req("start_trial", json!({})), None)
            .unwrap()
            .data
            .unwrap();
        assert_eq!(trial["name"], "试用示例");
        let status = bridge
            .execute(&req("project_status", json!({})), None)
            .unwrap()
            .data
            .unwrap();
        assert_eq!(status["trial"], true);
        let sample = bridge
            .execute(&req("register_trial_input", json!({"side": "left"})), None)
            .unwrap()
            .data
            .unwrap();
        assert_eq!(sample["file_name"], "s0_left.csv");
        assert!(bridge
            .execute(
                &req(
                    "register_trial_input",
                    json!({"side": "left", "path": "C:/tmp"})
                ),
                None
            )
            .is_err());
        let dir = std::env::temp_dir().join(format!("datarepro-open-{}", uuid::Uuid::new_v4()));
        let id = bridge
            .register_dir({
                std::fs::create_dir_all(&dir).unwrap();
                dir.clone()
            })
            .unwrap();
        assert!(bridge
            .execute(
                &req(
                    "create_project",
                    json!({"path": dir, "name": "x", "mode": "snapshot_only"})
                ),
                None
            )
            .is_err());
        bridge
            .execute(
                &req(
                    "create_project",
                    json!({"dir_id": id, "name": "对照", "mode": "snapshot_only"}),
                ),
                None,
            )
            .unwrap();
        let id = bridge.register_dir(dir.clone()).unwrap();
        bridge
            .execute(
                &req("open_project", json!({"dir_id": id, "readonly": true})),
                None,
            )
            .unwrap();
        let err = bridge
            .execute(&req("archive_run", json!({"run_id": "run_missing"})), None)
            .unwrap_err();
        assert!(err.contains("只读"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn history_commands_reject_paths_and_require_open_project() {
        let mut bridge = Bridge::new(Journal::open(std::path::Path::new(":memory:")).unwrap());
        let req = |op: &str, params: Value| {
            serde_json::from_value::<EnvelopeRequest>(json!({
                "operation": op, "protocol": 1, "request_id": "hist", "params": params
            }))
            .unwrap()
        };
        assert!(bridge
            .execute(&req("query_history", json!({})), None)
            .unwrap_err()
            .contains("尚未打开项目"));
        bridge
            .execute(&req("start_trial", json!({})), None)
            .unwrap();
        let history = bridge
            .execute(&req("query_history", json!({})), None)
            .unwrap()
            .data
            .unwrap();
        assert_eq!(history.as_array().unwrap().len(), 1);
        let filtered = bridge
            .execute(&req("query_history", json!({"version_label": "左"})), None)
            .unwrap()
            .data
            .unwrap();
        assert_eq!(filtered.as_array().unwrap().len(), 1);
        let missed = bridge
            .execute(
                &req("query_history", json!({"version_label": "不存在"})),
                None,
            )
            .unwrap()
            .data
            .unwrap();
        assert_eq!(missed.as_array().unwrap().len(), 0);
        let run_id = history[0]["run_id"].as_str().unwrap().to_string();
        let cloned = bridge
            .execute(&req("clone_run", json!({"run_id": run_id})), None)
            .unwrap()
            .data
            .unwrap();
        assert_eq!(cloned["source_run_id"], run_id);
        let after = bridge
            .execute(&req("query_history", json!({})), None)
            .unwrap()
            .data
            .unwrap();
        assert_eq!(after.as_array().unwrap().len(), 1);
        let preview = bridge
            .execute(
                &req(
                    "preview_cleanup",
                    json!({"action": "archive_run", "run_id": run_id}),
                ),
                None,
            )
            .unwrap()
            .data
            .unwrap();
        assert_eq!(preview["deletes_files"], false);
        assert!(bridge
            .execute(&req("clone_run", json!({"run_id": "run_missing"})), None)
            .is_err());
        assert!(bridge
            .execute(
                &req(
                    "rebind_input",
                    json!({"input_id": "inp_missing", "path": "C:/tmp/a.csv"})
                ),
                None
            )
            .is_err());
        assert!(bridge
            .execute(
                &req(
                    "rebind_input",
                    json!({"input_id": "inp_missing", "artifact_id": "not-selected"})
                ),
                None
            )
            .unwrap_err()
            .contains("未选择此制品"));
        assert!(bridge
            .execute(
                &req(
                    "preview_cleanup",
                    json!({"action": "archive_run", "run_id": "run_missing"})
                ),
                None
            )
            .is_err());
    }

    fn write_macro_xlsx(path: &std::path::Path) {
        use std::io::Write;
        let file = std::fs::File::create(path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default();
        zip.start_file("[Content_Types].xml", opts).unwrap();
        zip.write_all(br#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"/>"#).unwrap();
        zip.start_file("xl/workbook.xml", opts).unwrap();
        zip.write_all(br#"<?xml version="1.0" encoding="UTF-8"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Sheet1" sheetId="1" r:id="rId1"/></sheets></workbook>"#).unwrap();
        zip.start_file("xl/_rels/workbook.xml.rels", opts).unwrap();
        zip.write_all(br#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#).unwrap();
        zip.start_file("xl/worksheets/sheet1.xml", opts).unwrap();
        zip.write_all(br#"<?xml version="1.0" encoding="UTF-8"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData/></worksheet>"#).unwrap();
        zip.start_file("xl/vbaProject.bin", opts).unwrap();
        zip.write_all(b"FAKE_VBA_BINARY").unwrap();
        zip.finish().unwrap();
    }

    #[test]
    fn inspect_macro_xlsx_saves_blockers_and_replacing_file_drops_old_digest() {
        let csv = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/synthetic/s0/s0_left.csv");
        let other = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/synthetic/s0/s0_right_reordered.csv");
        let macro_path =
            std::env::temp_dir().join(format!("datarepro-macro-{}.xlsx", uuid::Uuid::new_v4()));
        write_macro_xlsx(&macro_path);
        let shared = Arc::new(Mutex::new(Bridge::new(
            Journal::open(std::path::Path::new(":memory:")).unwrap(),
        )));
        let inspect = |id: &str, full: bool| {
            serde_json::from_value::<EnvelopeRequest>(json!({
                "operation":"inspect","protocol":1,"request_id":"inspect-d605",
                "params":{"artifact_id": id, "full_scan": full}
            }))
            .unwrap()
        };
        let read = |run: &str| {
            shared
                .lock()
                .unwrap()
                .execute(
                    &serde_json::from_value(json!({
                        "operation":"inspect_result","protocol":1,"request_id":"read-d605",
                        "params":{"run_id": run}
                    }))
                    .unwrap(),
                    None,
                )
                .unwrap()
                .data
                .unwrap()
        };
        let first_id = shared.lock().unwrap().register(csv).unwrap();
        let first =
            Bridge::start_inspect(&shared, &inspect(&first_id, true), dummy_channel()).unwrap();
        let first_run = first.data.unwrap()["run_id"].as_str().unwrap().to_string();
        wait_terminal(&shared, &first_run);
        let first_result = read(&first_run);
        let first_digest = first_result["input_digest"].as_str().unwrap().to_string();
        assert_eq!(first_result["ok"], true);
        let second_id = shared.lock().unwrap().register(other).unwrap();
        let second =
            Bridge::start_inspect(&shared, &inspect(&second_id, true), dummy_channel()).unwrap();
        let second_run = second.data.unwrap()["run_id"].as_str().unwrap().to_string();
        wait_terminal(&shared, &second_run);
        let second_result = read(&second_run);
        assert_ne!(second_result["input_digest"], first_digest);
        assert_eq!(second_result["scanned_rows"], 10);
        let macro_id = shared.lock().unwrap().register(macro_path.clone()).unwrap();
        let blocked =
            Bridge::start_inspect(&shared, &inspect(&macro_id, true), dummy_channel()).unwrap();
        let blocked_run = blocked.data.unwrap()["run_id"]
            .as_str()
            .unwrap()
            .to_string();
        let page = wait_terminal(&shared, &blocked_run);
        assert_eq!(
            page["events"].as_array().unwrap().last().unwrap()["payload"]["exit_code"],
            2
        );
        let blocked_result = read(&blocked_run);
        assert_eq!(blocked_result["ok"], false);
        assert!(blocked_result["blockers"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["kind"] == "macro" && b["location"] == "xl/vbaProject.bin"));
        let _ = std::fs::remove_file(macro_path);
    }

    #[test]
    fn rule_commands_reject_paths_block_conflicts_and_keep_old_revision() {
        let mut bridge = Bridge::new(Journal::open(std::path::Path::new(":memory:")).unwrap());
        let req = |op: &str, params: Value| {
            serde_json::from_value::<EnvelopeRequest>(json!({
                "operation": op, "protocol": 1, "request_id": "rule", "params": params
            }))
            .unwrap()
        };
        assert!(bridge
            .execute(&req("load_rule_editor", json!({"path": "C:/tmp"})), None)
            .is_err());
        bridge
            .execute(&req("start_trial", json!({})), None)
            .unwrap();
        let editor = bridge
            .execute(&req("load_rule_editor", json!({})), None)
            .unwrap()
            .data
            .unwrap();
        let draft_id = editor["draft"]["draft_id"].as_str().unwrap().to_string();
        let profile_id = editor["latest_revision"]["profile_id"]
            .as_str()
            .unwrap()
            .to_string();
        let conflict = crate::project::S0_CONTRACT.replace(
            "\"ignored_fields\": []",
            "\"ignored_fields\": [{\"field\":\"sku\",\"reason\":\"非法忽略主键\"}]",
        );
        bridge
            .execute(
                &req(
                    "save_rule_draft",
                    json!({
                        "draft_id": draft_id,
                        "name": "试用规则",
                        "config_json": conflict,
                        "edit_reason": "故意冲突",
                        "base_profile_id": profile_id,
                        "base_revision": 1
                    }),
                ),
                None,
            )
            .unwrap();
        let compiled = bridge
            .execute(
                &req("compile_rule_draft", json!({"config_json": conflict})),
                None,
            )
            .unwrap()
            .data
            .unwrap();
        assert_eq!(compiled["can_run"], false);
        let err = bridge
            .execute(
                &req("freeze_rule_revision", json!({"draft_id": draft_id})),
                None,
            )
            .unwrap_err();
        assert!(err.contains("IGNORE_BUSINESS_KEY_FORBIDDEN"));
        assert!(bridge
            .execute(
                &req(
                    "preview_rule_impact",
                    json!({"path": "C:/tmp/a.csv", "config_json": crate::project::S0_CONTRACT})
                ),
                None
            )
            .is_err());
        let sample = bridge
            .execute(&req("register_trial_input", json!({"side": "left"})), None)
            .unwrap()
            .data
            .unwrap();
        let preview = bridge
            .execute(
                &req(
                    "preview_rule_impact",
                    json!({
                        "artifact_id": sample["artifact_id"],
                        "config_json": crate::project::S0_CONTRACT,
                        "full_scan": true
                    }),
                ),
                None,
            )
            .unwrap()
            .data
            .unwrap();
        assert_eq!(preview["can_run"], true);
        assert_eq!(preview["key_merge_risk_groups"], 0);
        bridge
            .execute(
                &req(
                    "save_rule_draft",
                    json!({
                        "draft_id": draft_id,
                        "name": "试用规则",
                        "config_json": crate::project::S0_CONTRACT,
                        "edit_reason": "纠正后保存",
                        "base_profile_id": profile_id,
                        "base_revision": 1
                    }),
                ),
                None,
            )
            .unwrap();
        let frozen = bridge
            .execute(
                &req("freeze_rule_revision", json!({"draft_id": draft_id})),
                None,
            )
            .unwrap()
            .data
            .unwrap();
        assert_eq!(frozen["revision"], 2);
        let old = bridge
            .execute(
                &req(
                    "get_rule_revision",
                    json!({"profile_id": profile_id, "revision": 1}),
                ),
                None,
            )
            .unwrap()
            .data
            .unwrap();
        assert_eq!(old["revision"], 1);
        assert_eq!(old["edit_reason"], "试用示例");
    }
}
