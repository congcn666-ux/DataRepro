use crate::bridge::Bridge;
use datarepro_core::baseline::BaselineDecisionKind;
use datarepro_core::candidate_cache::{CacheScope, CandidateCache};
use datarepro_core::candidate_verdict::CandidateVerdictKind;
use datarepro_core::chunk_search::search_chunks_with_gate;
use datarepro_core::contract::{RunEvent, RunEventKind};
use datarepro_core::diff::DiffItem;
use datarepro_core::project::ProjectMode;
use datarepro_core::reduce_budget::{
    check_before_dispatch, remaining_candidates, remaining_ms, BudgetObservation, ReduceBudget,
    ReduceCheckpoint, ReduceLogEntry, ReduceStopReason, DEFAULT_MAX_CANDIDATES,
    DEFAULT_SIDE_TIMEOUT_MS, DEFAULT_TOTAL_BUDGET_MS,
};
use datarepro_core::row_recheck::{
    decide_stability, recheck_rows, MinimalityKind, ReplayObservation,
};
use datarepro_core::tabular::CsvReadOptions;
use datarepro_core::target::FrozenTarget;
use datarepro_core::ExitCode;
use datarepro_infra::adapter_registry::AdapterRef;
use datarepro_infra::baseline_check::{run_baseline_check, BaselineCheckRequest};
use datarepro_infra::candidate_rebuild::rebuild_csv_candidate;
use datarepro_infra::candidate_verdict::judge_run_target;
use datarepro_infra::compare_service::CompareManifest;
use datarepro_infra::csv_reader::CsvStreamReader;
use datarepro_infra::diff_store::DiffStore;
use datarepro_infra::dual_compare::{run_dual_import_compare, DualImportCompareRequest};
use datarepro_infra::hash::{sha256_file_prefixed, sha256_prefixed};
use datarepro_infra::reduce_recover::{
    append_event, recover_child, save_parent_record, ParentReduceRecord,
};
use datarepro_infra::target_store::load_run_target;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeSet, HashMap},
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::Instant,
};

const MAX_BEST_ROWS_PREVIEW: usize = 64;
const MAX_SAMPLE_PREVIEW_LINES: usize = 20;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReduceTimings {
    pub trial_ms: u64,
    pub cache_ms: u64,
    pub verify_ms: u64,
    pub cleanup_ms: u64,
    pub total_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CurvePoint {
    pub seq: u64,
    pub judgment_index: u64,
    pub best_rows: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CandidateDetail {
    pub seq: u64,
    pub judgment_index: u64,
    pub row_count: usize,
    pub removed_ranges: Vec<String>,
    pub verdict: String,
    pub verdict_label: String,
    pub accepted: bool,
    pub reason: String,
    pub cost_ms: u64,
    pub from_cache: bool,
    pub best_rows_after: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReduceViewState {
    pub run_id: String,
    pub parent_run_id: String,
    pub status: String,
    pub status_label: String,
    pub stop_reason: Option<String>,
    pub original_rows: usize,
    pub best_rows_count: usize,
    pub best_rows: Vec<u64>,
    pub judgments: u64,
    pub hits: u64,
    pub misses: u64,
    pub unknowns: u64,
    pub cache_enabled: bool,
    pub cache_hits: u64,
    pub process_launches: u64,
    pub max_candidates: u64,
    pub used_candidates: u64,
    pub remaining_candidates: u64,
    pub total_budget_ms: u64,
    pub elapsed_ms: u64,
    pub remaining_ms: u64,
    pub side_timeout_ms: u64,
    pub timings_ms: ReduceTimings,
    pub independently_rechecked: bool,
    pub row_minimal: bool,
    pub stability: Option<String>,
    pub verified_label: String,
    pub can_continue: bool,
    pub cancel_requested: bool,
    pub recycle_status: String,
    pub sample_artifact_id: Option<String>,
    pub sample_digest: Option<String>,
    pub last_seq: u64,
    pub terminal: bool,
    pub curve: Vec<CurvePoint>,
    pub candidates: Vec<CandidateDetail>,
    #[serde(default)]
    pub unverified_items: Vec<String>,
    #[serde(default)]
    pub recovered_from_disk: bool,
    #[serde(default = "default_true")]
    pub parent_immutable: bool,
    pub error: Option<String>,
}

fn default_true() -> bool {
    true
}

#[derive(Default)]
pub struct ReduceRuntime {
    pub active_run_id: Option<String>,
    pub active_cancel: Option<Arc<AtomicBool>>,
    pub last_run_id: Option<String>,
    pub runs: HashMap<String, ReduceViewState>,
    pub events: HashMap<String, Vec<RunEvent>>,
    pub seen_seqs: HashMap<String, BTreeSet<u64>>,
    pub sample_artifacts: HashMap<String, PathBuf>,
}

impl ReduceRuntime {
    pub fn register_sample(&mut self, path: PathBuf) -> Result<String, String> {
        let canonical = path.canonicalize().map_err(|_| "无法访问已生成样本")?;
        if !canonical.is_file() {
            return Err("样本文件不存在".into());
        }
        let id = format!("sample_{}", uuid::Uuid::new_v4().simple());
        self.sample_artifacts.insert(id.clone(), canonical);
        Ok(id)
    }

    pub fn sample_path(&self, artifact_id: &str) -> Result<PathBuf, String> {
        let path = self
            .sample_artifacts
            .get(artifact_id)
            .ok_or("未登记的约简样本")?;
        if path.canonicalize().ok().as_ref() != Some(path) {
            return Err("约简样本已失效，请重新打开任务".into());
        }
        Ok(path.clone())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartReduceParams {
    #[serde(default)]
    pub max_candidates: Option<u64>,
    #[serde(default)]
    pub total_budget_ms: Option<u64>,
    #[serde(default)]
    pub side_timeout_ms: Option<u64>,
    #[serde(default)]
    pub cache_enabled: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LoadReduceParams {
    #[serde(default)]
    run_id: Option<String>,
    #[serde(default)]
    verdict: Option<String>,
    #[serde(default)]
    after_seq: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CancelReduceParams {
    #[serde(default)]
    run_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OpenSampleParams {
    artifact_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReopenReduceParams {
    run_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ResumeCheckpointParams {
    parent_reduce_run_id: String,
    #[serde(default)]
    max_candidates: Option<u64>,
    #[serde(default)]
    total_budget_ms: Option<u64>,
}

pub struct PreparedReduce {
    pub run_id: String,
    pub parent_run_id: String,
    pub project_dir: PathBuf,
    pub original_path: PathBuf,
    pub seed_path: PathBuf,
    pub left_adapter: AdapterRef,
    pub right_adapter: AdapterRef,
    pub profile_id: String,
    pub profile_revision: u32,
    pub target: FrozenTarget,
    pub budget: ReduceBudget,
    pub cache_enabled: bool,
    pub work_dir: PathBuf,
    pub original_rows: Vec<u64>,
    pub cancel: Arc<AtomicBool>,
}

pub fn handle(bridge: &mut Bridge, operation: &str, params: &Value) -> Result<Value, String> {
    match operation {
        "load_reduce_progress" => load_reduce_progress(bridge, params),
        "cancel_reduce" => cancel_reduce(bridge, params),
        "open_reduce_sample" => open_reduce_sample(bridge, params),
        "list_reduce_runs" => list_reduce_runs(bridge, params),
        "reopen_reduce_run" => reopen_reduce_run(bridge, params),
        "resume_reduce_from_checkpoint" => resume_reduce_from_checkpoint(bridge, params),
        _ => Err("未登记的桌面操作".into()),
    }
}

fn reject_paths(params: &Value, message: &str) -> Result<(), String> {
    let obj = params.as_object().ok_or(message)?;
    if obj.keys().any(|key| {
        matches!(
            key.as_str(),
            "path" | "file" | "dir" | "input" | "seed" | "executable" | "sample_path"
        )
    }) {
        return Err(message.into());
    }
    Ok(())
}

pub fn prepare_reduce(bridge: &mut Bridge, params: &Value) -> Result<PreparedReduce, String> {
    reject_paths(params, "启动约简不接受路径参数")?;
    let req: StartReduceParams =
        serde_json::from_value(params.clone()).map_err(|_| "无效约简预算参数")?;
    if bridge.reduce.active_run_id.is_some() {
        return Err("已有正在执行的约简任务".into());
    }
    let store = bridge.session.writable()?;
    let meta = store.meta().map_err(|e| e.to_string())?;
    if meta.mode != ProjectMode::DualImport {
        return Err("快照模式不能启动约简".into());
    }
    let project_dir = store.root().to_path_buf();
    let parent_run_id = bridge
        .session
        .run
        .last_run
        .clone()
        .ok_or("请先完成双导入比对并冻结差异目标")?;
    let manifest = load_compare_manifest(&project_dir, &parent_run_id)?;
    if !manifest.reduction_allowed {
        return Err(manifest
            .reduction_disabled_reason
            .unwrap_or_else(|| "当前运行缺少重放入口".into()));
    }
    let target = load_run_target(&project_dir, &parent_run_id)
        .map_err(|_| "请先在差异工作台选择差异并冻结重放目标".to_string())?;
    let original_path = bridge
        .session
        .run
        .input
        .clone()
        .ok_or("当前会话缺少已登记的原始输入")?;
    let seed_path = bridge
        .session
        .run
        .seed
        .clone()
        .ok_or("当前会话缺少已登记的种子文件")?;
    let left_adapter = bridge
        .session
        .run
        .left
        .clone()
        .ok_or("请先绑定左侧适配器")?;
    let right_adapter = bridge
        .session
        .run
        .right
        .clone()
        .ok_or("请先绑定右侧适配器")?;
    let original_rows = csv_logical_rows(&original_path, &CsvReadOptions::default())?;
    if original_rows.is_empty() {
        return Err("原始输入没有可约简的数据行".into());
    }
    let budget = ReduceBudget {
        max_candidates: req.max_candidates.unwrap_or(DEFAULT_MAX_CANDIDATES).max(1),
        total_budget_ms: req
            .total_budget_ms
            .unwrap_or(DEFAULT_TOTAL_BUDGET_MS)
            .max(1),
        side_timeout_ms: req
            .side_timeout_ms
            .unwrap_or(DEFAULT_SIDE_TIMEOUT_MS)
            .max(1_000),
    };
    let cache_enabled = req.cache_enabled.unwrap_or(true);
    let run_id = format!("run_reduce_{}", uuid::Uuid::new_v4().simple());
    let work_dir = project_dir.join("runs").join(&run_id);
    fs::create_dir_all(&work_dir).map_err(|e| e.to_string())?;
    let cancel = Arc::new(AtomicBool::new(false));
    let initial_count = original_rows.len();
    let state = ReduceViewState {
        run_id: run_id.clone(),
        parent_run_id: parent_run_id.clone(),
        status: "running".into(),
        status_label: "约简运行中".into(),
        stop_reason: None,
        original_rows: initial_count,
        best_rows_count: initial_count,
        best_rows: original_rows
            .iter()
            .copied()
            .take(MAX_BEST_ROWS_PREVIEW)
            .collect(),
        judgments: 0,
        hits: 0,
        misses: 0,
        unknowns: 0,
        cache_enabled,
        cache_hits: 0,
        process_launches: 0,
        max_candidates: budget.max_candidates,
        used_candidates: 0,
        remaining_candidates: budget.max_candidates,
        total_budget_ms: budget.total_budget_ms,
        elapsed_ms: 0,
        remaining_ms: budget.total_budget_ms,
        side_timeout_ms: budget.side_timeout_ms,
        timings_ms: ReduceTimings {
            trial_ms: 0,
            cache_ms: 0,
            verify_ms: 0,
            cleanup_ms: 0,
            total_ms: 0,
        },
        independently_rechecked: false,
        row_minimal: false,
        stability: None,
        verified_label: "尚未独立复验".into(),
        can_continue: false,
        cancel_requested: false,
        recycle_status: "约简运行中".into(),
        sample_artifact_id: None,
        sample_digest: None,
        last_seq: 0,
        terminal: false,
        curve: Vec::new(),
        candidates: Vec::new(),
        unverified_items: vec!["尚未完成独立复验".into(), "尚未确认逐行最小性".into()],
        recovered_from_disk: false,
        parent_immutable: true,
        error: None,
    };
    bridge.reduce.active_run_id = Some(run_id.clone());
    bridge.reduce.active_cancel = Some(Arc::clone(&cancel));
    bridge.reduce.last_run_id = Some(run_id.clone());
    bridge.reduce.runs.insert(run_id.clone(), state);
    bridge.reduce.events.insert(run_id.clone(), Vec::new());
    bridge
        .reduce
        .seen_seqs
        .insert(run_id.clone(), BTreeSet::new());
    bridge.jobs_active = true;
    Ok(PreparedReduce {
        run_id,
        parent_run_id,
        project_dir,
        original_path,
        seed_path,
        left_adapter,
        right_adapter,
        profile_id: manifest.profile_id,
        profile_revision: manifest.profile_revision,
        target,
        budget,
        cache_enabled,
        work_dir,
        original_rows,
        cancel,
    })
}

pub fn execute_reduce_worker(shared: Arc<Mutex<Bridge>>, prepared: PreparedReduce) {
    let run_id = prepared.run_id.clone();
    let events_path = prepared.work_dir.join("events.jsonl");
    let run_started = Instant::now();
    let outcome = run_reduce_pipeline(&shared, &prepared, &events_path, run_started);
    match outcome {
        Ok(exit_code) => {
            if let Ok(mut bridge) = shared.lock() {
                if let Some(state) = bridge.reduce.runs.get_mut(&run_id) {
                    state.timings_ms.total_ms = run_started.elapsed().as_millis() as u64;
                    state.elapsed_ms = state.timings_ms.total_ms;
                    state.remaining_ms = remaining_ms(&prepared.budget, state.elapsed_ms);
                    state.terminal = true;
                    let snapshot = state.clone();
                    let _ = persist_view_state(&prepared.work_dir, &snapshot);
                }
                let payload = bridge
                    .reduce
                    .runs
                    .get(&run_id)
                    .map(|state| {
                        json!({
                            "exit_code": exit_code,
                            "status": state.status,
                            "status_label": state.status_label,
                            "stop_reason": state.stop_reason,
                            "best_rows_count": state.best_rows_count,
                            "independently_rechecked": state.independently_rechecked,
                            "row_minimal": state.row_minimal,
                            "verified_label": state.verified_label,
                            "recycle_status": state.recycle_status,
                            "can_continue": state.can_continue,
                        })
                    })
                    .unwrap_or_else(|| json!({"exit_code": exit_code}));
                let _ = emit_reduce_event(
                    &mut bridge,
                    &events_path,
                    &run_id,
                    RunEventKind::Terminal,
                    "terminal",
                    Some(exit_code),
                    payload,
                );
                clear_active_reduce(&mut bridge, &run_id);
            }
        }
        Err(message) => {
            if let Ok(mut bridge) = shared.lock() {
                if let Some(state) = bridge.reduce.runs.get_mut(&run_id) {
                    state.status = "failed".into();
                    state.status_label = "约简失败".into();
                    state.verified_label = "未独立复验".into();
                    state.recycle_status = "子进程已回收".into();
                    state.error = Some(message.clone());
                    state.timings_ms.total_ms = run_started.elapsed().as_millis() as u64;
                    state.terminal = true;
                    let snapshot = state.clone();
                    let _ = persist_view_state(&prepared.work_dir, &snapshot);
                }
                let _ = emit_reduce_event(
                    &mut bridge,
                    &events_path,
                    &run_id,
                    RunEventKind::Terminal,
                    "failed",
                    Some(ExitCode::ExecutionError.as_i32()),
                    json!({
                        "exit_code": ExitCode::ExecutionError.as_i32(),
                        "status": "failed",
                        "error": message,
                    }),
                );
                clear_active_reduce(&mut bridge, &run_id);
            }
        }
    }
}

fn clear_active_reduce(bridge: &mut Bridge, run_id: &str) {
    if bridge.reduce.active_run_id.as_deref() == Some(run_id) {
        bridge.reduce.active_run_id = None;
        bridge.reduce.active_cancel = None;
    }
    bridge.jobs_active = false;
}

fn run_reduce_pipeline(
    shared: &Arc<Mutex<Bridge>>,
    prepared: &PreparedReduce,
    events_path: &Path,
    run_started: Instant,
) -> Result<i32, String> {
    let baseline_req = BaselineCheckRequest {
        project_dir: prepared.project_dir.clone(),
        original_path: prepared.original_path.clone(),
        seed_path: prepared.seed_path.clone(),
        left_adapter: prepared.left_adapter.clone(),
        right_adapter: prepared.right_adapter.clone(),
        contract_path: None,
        profile_id: Some(prepared.profile_id.clone()),
        profile_revision: Some(prepared.profile_revision),
        target: prepared.target.clone(),
        reuse_run_id: Some(prepared.parent_run_id.clone()),
        work_dir: prepared.work_dir.clone(),
        timeout_ms: prepared.budget.side_timeout_ms,
        csv_options: CsvReadOptions::default(),
    };
    let baseline_started = Instant::now();
    let baseline = run_baseline_check(&baseline_req).map_err(|e| e.to_string())?;
    let baseline_ms = baseline_started.elapsed().as_millis() as u64;
    if baseline.decision.kind != BaselineDecisionKind::AllowSearch {
        return Err(format!("基线未允许约简搜索: {}", baseline.decision.reason));
    }

    let original_digest = baseline.original_digest.clone();
    let target_digest =
        sha256_prefixed(&serde_json::to_vec(&prepared.target).map_err(|e| e.to_string())?);
    let scope = CacheScope {
        original_digest: original_digest.clone(),
        writer: "csv-v1".into(),
        left_build: prepared.left_adapter.fingerprint.clone(),
        right_build: prepared.right_adapter.fingerprint.clone(),
        seed_digest: prepared.target.binding.seed_digest.clone(),
        target_digest,
        profile_digest: prepared.target.binding.profile_digest.clone(),
    };

    let search_started = Instant::now();
    let cache = RefCell::new(if prepared.cache_enabled {
        CandidateCache::default()
    } else {
        CandidateCache::disabled()
    });
    let used = Cell::new(0_u64);
    let stop_reason = Cell::new(None::<ReduceStopReason>);
    let trial_ms = Cell::new(baseline_ms);
    let cache_ms = Cell::new(0_u64);
    let cleanup_ms = Cell::new(0_u64);
    let best_rows = RefCell::new(prepared.original_rows.clone());
    let logs = RefCell::new(Vec::<ReduceLogEntry>::new());
    let temp_files = RefCell::new(Vec::<PathBuf>::new());
    let seq_counter = Cell::new(0_u64);

    let gated = search_chunks_with_gate(
        &prepared.original_rows,
        |candidate| {
            let judgment_index = seq_counter.get() + 1;
            seq_counter.set(judgment_index);
            let before_best = best_rows.borrow().clone();
            let removed_ranges = compute_removed_ranges(&before_best, candidate);
            let before_cache_hits = cache.borrow().stats().cache_hits;
            let judge_started = Instant::now();
            let mut detail_reason = String::new();
            let mut candidate_file: Option<PathBuf> = None;
            let verdict = cache.borrow_mut().judge(&scope, candidate, false, || {
                match judge_candidate_rows(prepared, candidate, judgment_index) {
                    Ok((kind, reason, path)) => {
                        detail_reason = reason;
                        candidate_file = Some(path);
                        (kind, 2)
                    }
                    Err(err) => {
                        detail_reason = format!("执行异常记未知：{err}");
                        (CandidateVerdictKind::Unknown, 2)
                    }
                }
            });
            let cost_ms = judge_started.elapsed().as_millis() as u64;
            if let Some(path) = candidate_file {
                temp_files.borrow_mut().push(path);
            }
            let stats = cache.borrow().stats();
            let from_cache = stats.cache_hits > before_cache_hits;
            if from_cache {
                cache_ms.set(cache_ms.get().saturating_add(cost_ms));
                if detail_reason.is_empty() {
                    detail_reason = "复用同作用域候选缓存判定".into();
                }
            } else {
                trial_ms.set(trial_ms.get().saturating_add(cost_ms));
                if detail_reason.is_empty() {
                    detail_reason = default_verdict_reason(verdict);
                }
            }
            used.set(used.get().saturating_add(1));
            let accepted =
                verdict == CandidateVerdictKind::Hit && candidate.len() < before_best.len();
            if accepted {
                *best_rows.borrow_mut() = candidate.to_vec();
            }
            let best_after = best_rows.borrow().len();
            logs.borrow_mut().push(ReduceLogEntry {
                call_id: format!("cand-{judgment_index}"),
                rows: candidate.to_vec(),
                verdict,
                accepted,
            });

            let elapsed = search_started.elapsed().as_millis() as u64;
            let rem_cand = remaining_candidates(&prepared.budget, used.get());
            let rem_ms = remaining_ms(&prepared.budget, elapsed);

            if let Ok(mut bridge) = shared.lock() {
                let candidate_payload = json!({
                    "judgment_index": judgment_index,
                    "row_count": candidate.len(),
                    "removed_ranges": removed_ranges,
                    "verdict": verdict_code(verdict),
                    "verdict_label": verdict_label(verdict),
                    "accepted": accepted,
                    "reason": detail_reason,
                    "cost_ms": cost_ms,
                    "from_cache": from_cache,
                    "best_rows_after": best_after,
                    "used_candidates": used.get(),
                    "remaining_candidates": rem_cand,
                    "elapsed_ms": elapsed,
                    "remaining_ms": rem_ms,
                    "cache_hits": stats.cache_hits,
                    "process_launches": stats.process_launches,
                    "timings_ms": {
                        "trial_ms": trial_ms.get(),
                        "cache_ms": cache_ms.get(),
                        "verify_ms": 0,
                        "cleanup_ms": cleanup_ms.get(),
                        "total_ms": run_started.elapsed().as_millis() as u64,
                    },
                });
                if let Ok(event) = emit_reduce_event(
                    &mut bridge,
                    events_path,
                    &prepared.run_id,
                    RunEventKind::CandidateEvaluated,
                    "candidate",
                    None,
                    candidate_payload,
                ) {
                    apply_candidate_to_state(
                        &mut bridge,
                        &prepared.run_id,
                        &event,
                        judgment_index,
                        candidate,
                        &removed_ranges,
                        verdict,
                        accepted,
                        &detail_reason,
                        cost_ms,
                        from_cache,
                        &best_rows.borrow(),
                        used.get(),
                        rem_cand,
                        elapsed,
                        rem_ms,
                        stats.cache_hits,
                        stats.process_launches,
                        trial_ms.get(),
                        cache_ms.get(),
                        0,
                        cleanup_ms.get(),
                        run_started.elapsed().as_millis() as u64,
                    );
                }
                if accepted {
                    let _ = emit_reduce_event(
                        &mut bridge,
                        events_path,
                        &prepared.run_id,
                        RunEventKind::BestUpdated,
                        "best_updated",
                        None,
                        json!({
                            "best_rows_count": best_after,
                            "judgment_index": judgment_index,
                        }),
                    );
                }
                if let Some(snapshot) = bridge.reduce.runs.get(&prepared.run_id).cloned() {
                    let _ = persist_view_state(&prepared.work_dir, &snapshot);
                }
            }
            let live_cp = ReduceCheckpoint::from_best(
                best_rows.borrow().clone(),
                logs.borrow().clone(),
                rem_cand,
                rem_ms,
            );
            let _ = save_parent_record(
                &prepared.work_dir,
                &ParentReduceRecord {
                    run_id: prepared.run_id.clone(),
                    left_build: prepared.left_adapter.fingerprint.clone(),
                    right_build: prepared.right_adapter.fingerprint.clone(),
                    confirmed: true,
                    checkpoint: live_cp,
                },
            );
            verdict
        },
        || {
            let observation = BudgetObservation {
                used_candidates: used.get(),
                elapsed_ms: search_started.elapsed().as_millis() as u64,
                cancelled: prepared.cancel.load(Ordering::Relaxed),
            };
            match check_before_dispatch(&prepared.budget, &observation) {
                Ok(()) => true,
                Err(reason) => {
                    stop_reason.set(Some(reason));
                    false
                }
            }
        },
    );

    let stop = if gated.stopped_early {
        stop_reason
            .get()
            .unwrap_or(ReduceStopReason::CountExhausted)
    } else {
        ReduceStopReason::SearchFinished
    };

    let cleanup_started = Instant::now();
    for path in temp_files.borrow().iter() {
        let _ = fs::remove_file(path);
    }
    cleanup_ms.set(
        cleanup_ms
            .get()
            .saturating_add(cleanup_started.elapsed().as_millis() as u64),
    );

    let final_rows = best_rows.borrow().clone();
    let mut checkpoint = ReduceCheckpoint::from_best(
        final_rows.clone(),
        logs.borrow().clone(),
        remaining_candidates(&prepared.budget, used.get()),
        remaining_ms(
            &prepared.budget,
            search_started.elapsed().as_millis() as u64,
        ),
    );

    if stop != ReduceStopReason::SearchFinished {
        let product_path = prepared.work_dir.join("checkpoint_best.csv");
        let rebuilt = rebuild_csv_candidate(
            &prepared.original_path,
            &product_path,
            &final_rows,
            &CsvReadOptions::default(),
        )
        .map_err(|e| e.to_string())?;
        checkpoint.fingerprint = rebuilt.output_digest.clone();
        checkpoint.independently_rechecked = false;
        checkpoint.row_minimal = false;
        checkpoint.success = false;
        save_parent_record(
            &prepared.work_dir,
            &ParentReduceRecord {
                run_id: prepared.run_id.clone(),
                left_build: prepared.left_adapter.fingerprint.clone(),
                right_build: prepared.right_adapter.fingerprint.clone(),
                confirmed: true,
                checkpoint,
            },
        )
        .map_err(|e| e.to_string())?;
        let (status, status_label, stop_code, recycle_status) = match stop {
            ReduceStopReason::Cancelled => (
                "cancelled",
                "已取消（保留最后命中检查点）",
                "cancelled",
                "子进程已回收 · 已保留最后命中检查点",
            ),
            ReduceStopReason::TimeExhausted => (
                "partial",
                "部分完成 · 总时间预算耗尽",
                "time_exhausted",
                "子进程已回收 · 已保留最后命中检查点",
            ),
            ReduceStopReason::CountExhausted => (
                "partial",
                "部分完成 · 候选次数预算耗尽",
                "count_exhausted",
                "子进程已回收 · 已保留最后命中检查点",
            ),
            ReduceStopReason::SearchFinished => unreachable!(),
        };
        if let Ok(mut bridge) = shared.lock() {
            let sample_id = bridge.reduce.register_sample(product_path).ok();
            if let Some(state) = bridge.reduce.runs.get_mut(&prepared.run_id) {
                state.status = status.into();
                state.status_label = status_label.into();
                state.stop_reason = Some(stop_code.into());
                state.independently_rechecked = false;
                state.row_minimal = false;
                state.verified_label = "未独立复验（仅最后命中检查点，不宣称逐行最小）".into();
                state.unverified_items = vec![
                    format!("{status_label}，尚未执行独立两轮重放复验"),
                    "未完成逐行复检，不能宣称逐行最小".into(),
                ];
                state.can_continue = true;
                state.recycle_status = recycle_status.into();
                state.sample_artifact_id = sample_id;
                state.sample_digest = Some(rebuilt.output_digest);
                state.timings_ms.cleanup_ms = cleanup_ms.get();
            }
        }
        return Ok(ExitCode::Incomplete.as_i32());
    }

    let verify_started = Instant::now();
    let mut recheck_cache = CandidateCache::default();
    let mut recheck_seq = seq_counter.get();
    let recheck = recheck_rows(&final_rows, |remaining| {
        recheck_seq += 1;
        recheck_cache.judge(&scope, remaining, true, || {
            match judge_candidate_rows(prepared, remaining, recheck_seq) {
                Ok((kind, _, path)) => {
                    let _ = fs::remove_file(path);
                    (kind, 2)
                }
                Err(_) => (CandidateVerdictKind::Unknown, 2),
            }
        })
    });
    let product_path = prepared.work_dir.join("final.csv");
    let rebuilt = rebuild_csv_candidate(
        &prepared.original_path,
        &product_path,
        &recheck.best_rows,
        &CsvReadOptions::default(),
    )
    .map_err(|e| e.to_string())?;
    let first_run = compare_path(prepared, &product_path)?;
    let first_verdict = judge_run_target(&prepared.project_dir, &first_run, &prepared.target)
        .map_err(|e| e.to_string())?;
    let second_run = compare_path(prepared, &product_path)?;
    let second_verdict = judge_run_target(&prepared.project_dir, &second_run, &prepared.target)
        .map_err(|e| e.to_string())?;
    let fields_stable = diff_signature(&prepared.project_dir, &first_run)?
        == diff_signature(&prepared.project_dir, &second_run)?;
    let stability = decide_stability(&ReplayObservation {
        first: first_verdict.kind,
        second: second_verdict.kind,
        fields_stable,
    });
    let verify_ms = verify_started.elapsed().as_millis() as u64;
    if sha256_file_prefixed(&prepared.original_path)? != original_digest {
        return Err("约简核验后原件摘要发生变化".into());
    }

    let row_minimal = recheck.minimality == MinimalityKind::Confirmed;
    let success = row_minimal && stability.stable_case_allowed;
    checkpoint.best_rows = recheck.best_rows.clone();
    checkpoint.fingerprint = rebuilt.output_digest.clone();
    checkpoint.independently_rechecked = true;
    checkpoint.row_minimal = row_minimal;
    checkpoint.success = success;
    save_parent_record(
        &prepared.work_dir,
        &ParentReduceRecord {
            run_id: prepared.run_id.clone(),
            left_build: prepared.left_adapter.fingerprint.clone(),
            right_build: prepared.right_adapter.fingerprint.clone(),
            confirmed: true,
            checkpoint,
        },
    )
    .map_err(|e| e.to_string())?;

    if let Ok(mut bridge) = shared.lock() {
        let sample_id = bridge.reduce.register_sample(product_path).ok();
        if let Some(state) = bridge.reduce.runs.get_mut(&prepared.run_id) {
            state.best_rows_count = recheck.best_rows.len();
            state.best_rows = recheck
                .best_rows
                .iter()
                .copied()
                .take(MAX_BEST_ROWS_PREVIEW)
                .collect();
            state.status = if success { "completed" } else { "partial" }.into();
            state.status_label = if success {
                "约简完成（已独立复验）"
            } else {
                "搜索结束（复验未确认稳定最小）"
            }
            .into();
            state.stop_reason = Some("search_finished".into());
            state.independently_rechecked = true;
            state.row_minimal = row_minimal;
            state.stability = Some(format!("{:?}", stability.kind).to_lowercase());
            state.verified_label = if success {
                "已独立复验 · 逐行最小且双轮稳定复现"
            } else {
                "已独立复验 · 未确认稳定最小"
            }
            .into();
            state.unverified_items = if success {
                Vec::new()
            } else {
                vec!["复验未确认稳定逐行最小".into()]
            };
            state.can_continue = !success;
            state.recycle_status = "子进程已回收".into();
            state.sample_artifact_id = sample_id;
            state.sample_digest = Some(rebuilt.output_digest);
            state.timings_ms.verify_ms = verify_ms;
            state.timings_ms.cleanup_ms = cleanup_ms.get();
        }
    }
    Ok(if success {
        ExitCode::Ok.as_i32()
    } else {
        ExitCode::Incomplete.as_i32()
    })
}

#[allow(clippy::too_many_arguments)]
fn apply_candidate_to_state(
    bridge: &mut Bridge,
    run_id: &str,
    event: &RunEvent,
    judgment_index: u64,
    candidate: &[u64],
    removed_ranges: &[String],
    verdict: CandidateVerdictKind,
    accepted: bool,
    reason: &str,
    cost_ms: u64,
    from_cache: bool,
    best_rows: &[u64],
    used_candidates: u64,
    rem_candidates: u64,
    elapsed_ms: u64,
    rem_ms: u64,
    cache_hits: u64,
    process_launches: u64,
    trial_ms: u64,
    cache_ms: u64,
    verify_ms: u64,
    cleanup_ms: u64,
    total_ms: u64,
) {
    let seen = bridge.reduce.seen_seqs.entry(run_id.into()).or_default();
    if !seen.insert(event.seq) {
        return;
    }
    let Some(state) = bridge.reduce.runs.get_mut(run_id) else {
        return;
    };
    let prev_best = state.best_rows_count;
    let next_best = if accepted {
        prev_best.min(best_rows.len())
    } else {
        prev_best
    };
    state.best_rows_count = next_best;
    if accepted && best_rows.len() <= prev_best {
        state.best_rows = best_rows
            .iter()
            .copied()
            .take(MAX_BEST_ROWS_PREVIEW)
            .collect();
    }
    state.judgments = state.judgments.saturating_add(1);
    match verdict {
        CandidateVerdictKind::Hit => state.hits = state.hits.saturating_add(1),
        CandidateVerdictKind::Miss => state.misses = state.misses.saturating_add(1),
        CandidateVerdictKind::Unknown => state.unknowns = state.unknowns.saturating_add(1),
    }
    state.used_candidates = used_candidates;
    state.remaining_candidates = rem_candidates;
    state.elapsed_ms = elapsed_ms;
    state.remaining_ms = rem_ms;
    state.cache_hits = cache_hits;
    state.process_launches = process_launches;
    state.timings_ms = ReduceTimings {
        trial_ms,
        cache_ms,
        verify_ms,
        cleanup_ms,
        total_ms,
    };
    state.last_seq = state.last_seq.max(event.seq);
    state.curve.push(CurvePoint {
        seq: event.seq,
        judgment_index,
        best_rows: next_best,
    });
    state.candidates.push(CandidateDetail {
        seq: event.seq,
        judgment_index,
        row_count: candidate.len(),
        removed_ranges: removed_ranges.to_vec(),
        verdict: verdict_code(verdict).into(),
        verdict_label: verdict_label(verdict).into(),
        accepted,
        reason: reason.into(),
        cost_ms,
        from_cache,
        best_rows_after: next_best,
    });
}

fn emit_reduce_event(
    bridge: &mut Bridge,
    events_path: &Path,
    run_id: &str,
    kind: RunEventKind,
    stage: &str,
    exit: Option<i32>,
    payload: Value,
) -> Result<RunEvent, String> {
    let event = bridge.emit_with_payload(run_id, kind, stage, exit, payload)?;
    let _ = append_event(events_path, &event);
    bridge
        .reduce
        .events
        .entry(run_id.into())
        .or_default()
        .push(event.clone());
    if let Some(state) = bridge.reduce.runs.get_mut(run_id) {
        state.last_seq = state.last_seq.max(event.seq);
    }
    Ok(event)
}

fn load_reduce_progress(bridge: &mut Bridge, params: &Value) -> Result<Value, String> {
    reject_paths(params, "读取约简进度不接受路径参数")?;
    let req: LoadReduceParams =
        serde_json::from_value(params.clone()).map_err(|_| "无效约简查询参数")?;
    let run_id = req
        .run_id
        .or_else(|| bridge.reduce.last_run_id.clone())
        .ok_or("尚未启动约简任务")?;
    let state = bridge
        .reduce
        .runs
        .get(&run_id)
        .ok_or("找不到指定的约简任务")?;
    let filter = req.verdict.as_deref().unwrap_or("all");
    if !matches!(filter, "all" | "hit" | "miss" | "unknown") {
        return Err("无效候选筛选条件".into());
    }
    let filtered: Vec<CandidateDetail> = state
        .candidates
        .iter()
        .filter(|item| filter == "all" || item.verdict == filter)
        .cloned()
        .collect();
    let after_seq = req.after_seq.unwrap_or(0);
    let events: Vec<RunEvent> = bridge
        .reduce
        .events
        .get(&run_id)
        .map(|list| {
            list.iter()
                .filter(|event| event.seq > after_seq)
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    let mut value = serde_json::to_value(state).map_err(|e| e.to_string())?;
    if let Some(obj) = value.as_object_mut() {
        obj.insert("candidates".into(), json!(filtered));
        obj.insert("total_candidates".into(), json!(state.candidates.len()));
        obj.insert("verdict_filter".into(), json!(filter));
        obj.insert("events".into(), json!(events));
    }
    Ok(value)
}

fn cancel_reduce(bridge: &mut Bridge, params: &Value) -> Result<Value, String> {
    reject_paths(params, "取消约简不接受路径参数")?;
    let req: CancelReduceParams =
        serde_json::from_value(params.clone()).map_err(|_| "无效取消参数")?;
    let run_id = req
        .run_id
        .or_else(|| bridge.reduce.active_run_id.clone())
        .or_else(|| bridge.reduce.last_run_id.clone())
        .ok_or("没有可取消的约简任务")?;
    let already_requested = bridge
        .reduce
        .runs
        .get(&run_id)
        .is_some_and(|state| state.cancel_requested || state.terminal);
    if let Some(cancel) = &bridge.reduce.active_cancel {
        if bridge.reduce.active_run_id.as_deref() == Some(run_id.as_str()) {
            cancel.store(true, Ordering::Relaxed);
        }
    }
    if !already_requested {
        if let Some(state) = bridge.reduce.runs.get_mut(&run_id) {
            state.cancel_requested = true;
            state.recycle_status = "等待子进程回收，将保留最后命中检查点".into();
        }
        if bridge.db.last_kind(&run_id)? != Some(RunEventKind::CancelRequested) {
            if let Ok(event) = bridge.emit_with_payload(
                &run_id,
                RunEventKind::CancelRequested,
                "cancel",
                None,
                json!({}),
            ) {
                if let Ok(store) = bridge.session.opened() {
                    let events_path = store.root().join("runs").join(&run_id).join("events.jsonl");
                    let _ = append_event(&events_path, &event);
                }
                bridge
                    .reduce
                    .events
                    .entry(run_id.clone())
                    .or_default()
                    .push(event);
            }
        }
    }
    let state = bridge
        .reduce
        .runs
        .get(&run_id)
        .ok_or("找不到指定的约简任务")?;
    Ok(json!({
        "run_id": run_id,
        "cancel_requested": state.cancel_requested,
        "duplicate_ignored": already_requested,
        "terminal": state.terminal,
        "recycle_status": state.recycle_status,
        "best_rows_count": state.best_rows_count,
    }))
}

fn open_reduce_sample(bridge: &mut Bridge, params: &Value) -> Result<Value, String> {
    reject_paths(params, "打开样本只接受已登记制品标识")?;
    let req: OpenSampleParams =
        serde_json::from_value(params.clone()).map_err(|_| "缺少样本制品标识")?;
    let path = bridge.reduce.sample_path(&req.artifact_id)?;
    let digest = sha256_file_prefixed(&path)?;
    let content = fs::read_to_string(&path).map_err(|e| e.to_string())?;
    let all_lines: Vec<String> = content.lines().map(|line| line.to_string()).collect();
    let preview: Vec<String> = all_lines
        .iter()
        .take(MAX_SAMPLE_PREVIEW_LINES)
        .cloned()
        .collect();
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("sample.csv")
        .to_string();
    Ok(json!({
        "artifact_id": req.artifact_id,
        "file_name": file_name,
        "digest": digest,
        "line_count": all_lines.len(),
        "data_row_count": all_lines.len().saturating_sub(1),
        "preview_lines": preview,
    }))
}

fn validate_reduce_run_id(run_id: &str) -> Result<(), String> {
    if !run_id.starts_with("run_reduce_")
        || run_id.len() > 80
        || !run_id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
    {
        return Err("无效的约简运行标识".into());
    }
    Ok(())
}

fn list_reduce_runs(bridge: &mut Bridge, params: &Value) -> Result<Value, String> {
    reject_paths(params, "约简历史列表不接受路径参数")?;
    if params.as_object().is_none_or(|p| !p.is_empty()) {
        return Err("约简历史列表不接受额外参数".into());
    }
    let project_dir = bridge.session.opened()?.root().to_path_buf();
    let runs_dir = project_dir.join("runs");
    let mut ids = BTreeSet::new();
    for id in bridge.reduce.runs.keys() {
        ids.insert(id.clone());
    }
    if runs_dir.is_dir() {
        for entry in fs::read_dir(&runs_dir).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            if entry.path().is_dir() {
                if let Some(name) = entry.file_name().to_str() {
                    if name.starts_with("run_reduce_") {
                        ids.insert(name.to_string());
                    }
                }
            }
        }
    }
    let mut items = Vec::new();
    for run_id in ids {
        if let Some(live) = bridge.reduce.runs.get(&run_id) {
            let has_cp = runs_dir.join(&run_id).join("parent.json").is_file();
            items.push(json!({
                "run_id": live.run_id,
                "parent_run_id": live.parent_run_id,
                "status": live.status,
                "status_label": live.status_label,
                "best_rows_count": live.best_rows_count,
                "original_rows": live.original_rows,
                "judgments": live.judgments,
                "independently_rechecked": live.independently_rechecked,
                "can_continue": live.can_continue,
                "has_checkpoint": has_cp,
                "recovered_from_disk": live.recovered_from_disk,
            }));
            continue;
        }
        let dir = runs_dir.join(&run_id);
        if let Ok((state, _)) = reconstruct_from_disk(&dir, &run_id) {
            let has_cp = dir.join("parent.json").is_file();
            items.push(json!({
                "run_id": state.run_id,
                "parent_run_id": state.parent_run_id,
                "status": state.status,
                "status_label": state.status_label,
                "best_rows_count": state.best_rows_count,
                "original_rows": state.original_rows,
                "judgments": state.judgments,
                "independently_rechecked": state.independently_rechecked,
                "can_continue": state.can_continue,
                "has_checkpoint": has_cp,
                "recovered_from_disk": true,
            }));
        }
    }
    Ok(json!({ "runs": items }))
}

fn reopen_reduce_run(bridge: &mut Bridge, params: &Value) -> Result<Value, String> {
    reject_paths(params, "重开约简任务不接受路径参数")?;
    let req: ReopenReduceParams =
        serde_json::from_value(params.clone()).map_err(|_| "缺少约简运行标识")?;
    validate_reduce_run_id(&req.run_id)?;

    // 若该任务仍在当前进程运行（中途离开再回到任务），直接返回实时状态而不重启
    if bridge.reduce.active_run_id.as_deref() == Some(req.run_id.as_str()) {
        if let Some(live) = bridge.reduce.runs.get(&req.run_id) {
            bridge.reduce.last_run_id = Some(req.run_id.clone());
            let events = bridge
                .reduce
                .events
                .get(&req.run_id)
                .cloned()
                .unwrap_or_default();
            let mut val = serde_json::to_value(live).map_err(|e| e.to_string())?;
            if let Some(obj) = val.as_object_mut() {
                obj.insert("total_candidates".into(), json!(live.candidates.len()));
                obj.insert("verdict_filter".into(), json!("all"));
                obj.insert("events".into(), json!(events));
            }
            return Ok(val);
        }
    }

    let project_dir = bridge.session.opened()?.root().to_path_buf();
    let run_dir = project_dir.join("runs").join(&req.run_id);
    if !run_dir.is_dir() {
        return Err("找不到指定的历史约简记录".into());
    }
    let (mut state, events) = reconstruct_from_disk(&run_dir, &req.run_id)?;
    let sample_candidate = if run_dir.join("final.csv").is_file() {
        Some(run_dir.join("final.csv"))
    } else if run_dir.join("checkpoint_best.csv").is_file() {
        Some(run_dir.join("checkpoint_best.csv"))
    } else {
        None
    };
    if let Some(sample_path) = sample_candidate {
        state.sample_digest = sha256_file_prefixed(&sample_path).ok();
        state.sample_artifact_id = bridge.reduce.register_sample(sample_path).ok();
    } else {
        state.sample_artifact_id = None;
    }

    let seen: BTreeSet<u64> = events.iter().map(|ev| ev.seq).collect();
    bridge.reduce.last_run_id = Some(req.run_id.clone());
    bridge.reduce.runs.insert(req.run_id.clone(), state.clone());
    bridge
        .reduce
        .events
        .insert(req.run_id.clone(), events.clone());
    bridge.reduce.seen_seqs.insert(req.run_id.clone(), seen);

    let mut val = serde_json::to_value(&state).map_err(|e| e.to_string())?;
    if let Some(obj) = val.as_object_mut() {
        obj.insert("total_candidates".into(), json!(state.candidates.len()));
        obj.insert("verdict_filter".into(), json!("all"));
        obj.insert("events".into(), json!(events));
    }
    Ok(val)
}

fn reconstruct_from_disk(
    run_dir: &Path,
    run_id: &str,
) -> Result<(ReduceViewState, Vec<RunEvent>), String> {
    let events_path = run_dir.join("events.jsonl");
    let state_path = run_dir.join("reduce_state.json");
    let parent_path = run_dir.join("parent.json");

    let mut events = Vec::new();
    let mut seen = BTreeSet::new();
    if events_path.is_file() {
        let text = fs::read_to_string(&events_path).map_err(|e| e.to_string())?;
        for line in text.lines() {
            if line.trim().is_empty() {
                continue;
            }
            if let Ok(event) = serde_json::from_str::<RunEvent>(line) {
                if event.run_id == run_id && event.seq > 0 && seen.insert(event.seq) {
                    events.push(event);
                }
            }
        }
    }
    events.sort_by_key(|ev| ev.seq);

    let parent: Option<ParentReduceRecord> = if parent_path.is_file() {
        fs::read(&parent_path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
    } else {
        None
    };

    let mut state = if state_path.is_file() {
        let bytes = fs::read(&state_path).map_err(|e| e.to_string())?;
        serde_json::from_slice::<ReduceViewState>(&bytes).map_err(|e| e.to_string())?
    } else if let Some(ref rec) = parent {
        let original = events
            .iter()
            .find(|ev| ev.event == RunEventKind::Started)
            .and_then(|ev| ev.payload.get("original_rows"))
            .and_then(Value::as_u64)
            .map(|n| n as usize)
            .unwrap_or(rec.checkpoint.best_rows.len());
        let parent_run_id = events
            .iter()
            .find(|ev| ev.event == RunEventKind::Started)
            .and_then(|ev| ev.payload.get("parent_run_id"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let max_candidates = events
            .iter()
            .find(|ev| ev.event == RunEventKind::Started)
            .and_then(|ev| ev.payload.get("max_candidates"))
            .and_then(Value::as_u64)
            .unwrap_or(DEFAULT_MAX_CANDIDATES);
        let total_budget_ms = events
            .iter()
            .find(|ev| ev.event == RunEventKind::Started)
            .and_then(|ev| ev.payload.get("total_budget_ms"))
            .and_then(Value::as_u64)
            .unwrap_or(DEFAULT_TOTAL_BUDGET_MS);
        ReduceViewState {
            run_id: run_id.into(),
            parent_run_id,
            status: "interrupted".into(),
            status_label: "异常中断（已按持久事件恢复）".into(),
            stop_reason: Some("interrupted".into()),
            original_rows: original,
            best_rows_count: rec.checkpoint.best_rows.len(),
            best_rows: rec
                .checkpoint
                .best_rows
                .iter()
                .copied()
                .take(MAX_BEST_ROWS_PREVIEW)
                .collect(),
            judgments: 0,
            hits: 0,
            misses: 0,
            unknowns: 0,
            cache_enabled: true,
            cache_hits: 0,
            process_launches: 0,
            max_candidates,
            used_candidates: 0,
            remaining_candidates: rec.checkpoint.remaining_candidates,
            total_budget_ms,
            elapsed_ms: total_budget_ms.saturating_sub(rec.checkpoint.remaining_ms),
            remaining_ms: rec.checkpoint.remaining_ms,
            side_timeout_ms: DEFAULT_SIDE_TIMEOUT_MS,
            timings_ms: ReduceTimings {
                trial_ms: 0,
                cache_ms: 0,
                verify_ms: 0,
                cleanup_ms: 0,
                total_ms: 0,
            },
            independently_rechecked: rec.checkpoint.independently_rechecked,
            row_minimal: rec.checkpoint.row_minimal,
            stability: None,
            verified_label: "未独立复验（仅最后命中检查点，不宣称逐行最小）".into(),
            can_continue: !rec.checkpoint.success,
            cancel_requested: false,
            recycle_status: "重开恢复 · 父运行只读保护 · 无活动子进程".into(),
            sample_artifact_id: None,
            sample_digest: Some(rec.checkpoint.fingerprint.clone()),
            last_seq: 0,
            terminal: false,
            curve: Vec::new(),
            candidates: Vec::new(),
            unverified_items: vec![
                "强制中断前未完成独立两轮重放复验".into(),
                "未完成逐行复检，不能宣称逐行最小".into(),
            ],
            recovered_from_disk: true,
            parent_immutable: true,
            error: None,
        }
    } else {
        return Err("缺少可恢复的约简状态或检查点".into());
    };

    // 用持久事件流补齐任何尚未写入 reduce_state.json 的事件（幂等按 seq 去重）
    let mut existing_seqs: BTreeSet<u64> = state.candidates.iter().map(|c| c.seq).collect();
    let mut has_terminal = false;
    let mut has_cancel = state.cancel_requested;
    for ev in &events {
        state.last_seq = state.last_seq.max(ev.seq);
        match ev.event {
            RunEventKind::CandidateEvaluated => {
                if existing_seqs.insert(ev.seq) {
                    let payload = &ev.payload;
                    let verdict = payload
                        .get("verdict")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown");
                    let row_count = payload
                        .get("row_count")
                        .and_then(Value::as_u64)
                        .map(|n| n as usize)
                        .unwrap_or(state.best_rows_count);
                    let accepted = payload.get("accepted").and_then(Value::as_bool) == Some(true)
                        && verdict == "hit"
                        && row_count < state.best_rows_count;
                    if accepted {
                        state.best_rows_count = state.best_rows_count.min(row_count);
                    }
                    let judgment_index = payload
                        .get("judgment_index")
                        .and_then(Value::as_u64)
                        .unwrap_or(state.judgments + 1);
                    state.judgments = state.judgments.saturating_add(1);
                    match verdict {
                        "hit" => state.hits = state.hits.saturating_add(1),
                        "miss" => state.misses = state.misses.saturating_add(1),
                        _ => state.unknowns = state.unknowns.saturating_add(1),
                    }
                    state.used_candidates = payload
                        .get("used_candidates")
                        .and_then(Value::as_u64)
                        .unwrap_or(state.used_candidates + 1);
                    state.remaining_candidates = payload
                        .get("remaining_candidates")
                        .and_then(Value::as_u64)
                        .unwrap_or(state.max_candidates.saturating_sub(state.used_candidates));
                    let removed_ranges = payload
                        .get("removed_ranges")
                        .and_then(Value::as_array)
                        .map(|arr| {
                            arr.iter()
                                .filter_map(Value::as_str)
                                .map(str::to_string)
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or_else(|| vec!["无删行".into()]);
                    state.curve.push(CurvePoint {
                        seq: ev.seq,
                        judgment_index,
                        best_rows: state.best_rows_count,
                    });
                    state.candidates.push(CandidateDetail {
                        seq: ev.seq,
                        judgment_index,
                        row_count,
                        removed_ranges,
                        verdict: verdict.into(),
                        verdict_label: payload
                            .get("verdict_label")
                            .and_then(Value::as_str)
                            .unwrap_or(verdict)
                            .into(),
                        accepted,
                        reason: payload
                            .get("reason")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .into(),
                        cost_ms: payload.get("cost_ms").and_then(Value::as_u64).unwrap_or(0),
                        from_cache: payload
                            .get("from_cache")
                            .and_then(Value::as_bool)
                            .unwrap_or(false),
                        best_rows_after: state.best_rows_count,
                    });
                }
            }
            RunEventKind::CancelRequested => {
                has_cancel = true;
            }
            RunEventKind::Terminal => {
                has_terminal = true;
            }
            _ => {}
        }
    }

    if let Some(ref rec) = parent {
        if rec.confirmed && rec.checkpoint.best_rows.len() <= state.best_rows_count {
            state.best_rows_count = rec.checkpoint.best_rows.len();
            state.best_rows = rec
                .checkpoint
                .best_rows
                .iter()
                .copied()
                .take(MAX_BEST_ROWS_PREVIEW)
                .collect();
        }
    }

    state.recovered_from_disk = true;
    state.parent_immutable = true;
    state.cancel_requested = has_cancel;

    if !has_terminal && !state.terminal {
        state.status = if has_cancel {
            "cancelled".into()
        } else {
            "interrupted".into()
        };
        state.status_label = if has_cancel {
            "已取消（重开已恢复最后命中检查点）".into()
        } else {
            "异常中断（重开已按持久事件恢复）".into()
        };
        state.stop_reason = Some(
            if has_cancel {
                "cancelled"
            } else {
                "interrupted"
            }
            .into(),
        );
        state.independently_rechecked = false;
        state.row_minimal = false;
        state.can_continue = true;
        state.verified_label = "未独立复验（仅最后命中检查点，不宣称逐行最小）".into();
        state.recycle_status = "重开恢复 · 无活动子进程 · 父运行只读保护".into();
        state.unverified_items = vec![
            if has_cancel {
                "取消前未完成独立两轮重放复验".into()
            } else {
                "异常中断前未完成独立两轮重放复验".into()
            },
            "未完成逐行复检，不能宣称逐行最小".into(),
        ];
    } else if !state.independently_rechecked && state.unverified_items.is_empty() {
        state.unverified_items = vec![
            "尚未完成独立两轮重放复验".into(),
            "未完成逐行复检，不能宣称逐行最小".into(),
        ];
    }

    Ok((state, events))
}

fn resume_reduce_from_checkpoint(bridge: &mut Bridge, params: &Value) -> Result<Value, String> {
    reject_paths(params, "检查点恢复不接受路径参数")?;
    let req: ResumeCheckpointParams =
        serde_json::from_value(params.clone()).map_err(|_| "缺少父约简运行标识")?;
    validate_reduce_run_id(&req.parent_reduce_run_id)?;
    let store = bridge.session.writable()?;
    let project_dir = store.root().to_path_buf();
    let parent_dir = project_dir.join("runs").join(&req.parent_reduce_run_id);
    let parent_file = parent_dir.join("parent.json");
    if !parent_file.is_file() {
        return Err("父运行缺少已确认检查点，请回到原件重新约简".into());
    }
    let left = bridge
        .session
        .run
        .left
        .clone()
        .ok_or("恢复前请先绑定左侧适配器")?;
    let right = bridge
        .session
        .run
        .right
        .clone()
        .ok_or("恢复前请先绑定右侧适配器")?;
    let before_digest = sha256_file_prefixed(&parent_file)?;
    let child_run_id = format!("run_reduce_child_{}", uuid::Uuid::new_v4().simple());

    // 在独立子目录中按当前构建重验父检查点（若异版本，recover_child 会立即拒绝而不改写父运行）
    let original_path = bridge
        .session
        .run
        .input
        .clone()
        .ok_or("恢复前请先绑定原始输入")?;
    let seed_path = bridge
        .session
        .run
        .seed
        .clone()
        .ok_or("恢复前请先绑定种子文件")?;
    let (parent_view, _) = reconstruct_from_disk(&parent_dir, &req.parent_reduce_run_id)?;
    let compare_run_id = if !parent_view.parent_run_id.is_empty() {
        parent_view.parent_run_id.clone()
    } else {
        bridge
            .session
            .run
            .last_run
            .clone()
            .ok_or("找不到父比较运行标识")?
    };
    let manifest = load_compare_manifest(&project_dir, &compare_run_id)?;
    let target = load_run_target(&project_dir, &compare_run_id)
        .map_err(|_| "找不到冻结目标，请回到原件重新约简".to_string())?;
    let child_dir = project_dir.join("runs").join(&child_run_id);

    let recovered = recover_child(
        &parent_dir,
        &child_run_id,
        &left.fingerprint,
        &right.fingerprint,
        |rows| {
            let _ = fs::create_dir_all(&child_dir);
            let check_csv = child_dir.join("reverify_checkpoint.csv");
            if rebuild_csv_candidate(&original_path, &check_csv, rows, &CsvReadOptions::default())
                .is_err()
            {
                return CandidateVerdictKind::Unknown;
            }
            let compared = run_dual_import_compare(&DualImportCompareRequest {
                project_dir: project_dir.clone(),
                input_path: check_csv,
                seed_path: seed_path.clone(),
                left_adapter: left.clone(),
                right_adapter: right.clone(),
                contract_path: None,
                profile_id: Some(manifest.profile_id.clone()),
                profile_revision: Some(manifest.profile_revision),
                baseline_label: "baseline-A".into(),
                candidate_label: "candidate-B".into(),
                request_reduce: false,
                timeout_ms: DEFAULT_SIDE_TIMEOUT_MS,
            });
            match compared {
                Ok(done) => judge_run_target(&project_dir, &done.manifest.run_id, &target)
                    .map(|verdict| verdict.kind)
                    .unwrap_or(CandidateVerdictKind::Unknown),
                Err(_) => CandidateVerdictKind::Unknown,
            }
        },
    )
    .map_err(|e| e.to_string())?;

    let after_digest = sha256_file_prefixed(&parent_file)?;
    if before_digest != after_digest {
        return Err("父运行记录意外变化，已中止恢复".into());
    }

    fs::create_dir_all(&child_dir).map_err(|e| e.to_string())?;
    let max_candidates = req
        .max_candidates
        .unwrap_or(recovered.remaining_candidates.max(1));
    let total_budget_ms = req.total_budget_ms.unwrap_or(DEFAULT_TOTAL_BUDGET_MS);
    let child_state = ReduceViewState {
        run_id: recovered.child_run_id.clone(),
        parent_run_id: compare_run_id,
        status: "ready".into(),
        status_label: format!(
            "已从父任务 {} 核验恢复子任务（父运行只读未改）",
            recovered.parent_run_id
        ),
        stop_reason: None,
        original_rows: parent_view.original_rows,
        best_rows_count: recovered.best_rows.len(),
        best_rows: recovered
            .best_rows
            .iter()
            .copied()
            .take(MAX_BEST_ROWS_PREVIEW)
            .collect(),
        judgments: 0,
        hits: 0,
        misses: 0,
        unknowns: 0,
        cache_enabled: true,
        cache_hits: 0,
        process_launches: 0,
        max_candidates,
        used_candidates: 0,
        remaining_candidates: max_candidates,
        total_budget_ms,
        elapsed_ms: 0,
        remaining_ms: total_budget_ms,
        side_timeout_ms: DEFAULT_SIDE_TIMEOUT_MS,
        timings_ms: ReduceTimings {
            trial_ms: 0,
            cache_ms: 0,
            verify_ms: 0,
            cleanup_ms: 0,
            total_ms: 0,
        },
        independently_rechecked: false,
        row_minimal: false,
        stability: None,
        verified_label: "已重验父检查点命中，尚未完成独立最小复验".into(),
        can_continue: true,
        cancel_requested: false,
        recycle_status: "子任务已建立 · 父运行只读保护未改".into(),
        sample_artifact_id: None,
        sample_digest: parent_view.sample_digest,
        last_seq: 0,
        terminal: false,
        curve: Vec::new(),
        candidates: Vec::new(),
        unverified_items: vec!["子任务已重验父检查点，尚未完成最终逐行最小复验".into()],
        recovered_from_disk: true,
        parent_immutable: true,
        error: None,
    };
    persist_view_state(&child_dir, &child_state)?;
    bridge.reduce.last_run_id = Some(recovered.child_run_id.clone());
    bridge
        .reduce
        .runs
        .insert(recovered.child_run_id.clone(), child_state);

    Ok(json!({
        "child_run_id": recovered.child_run_id,
        "parent_reduce_run_id": recovered.parent_run_id,
        "best_rows_count": recovered.best_rows.len(),
        "remaining_candidates": max_candidates,
        "parent_digest_unchanged": true,
    }))
}

fn judge_candidate_rows(
    prepared: &PreparedReduce,
    rows: &[u64],
    seq: u64,
) -> Result<(CandidateVerdictKind, String, PathBuf), String> {
    let path = prepared.work_dir.join(format!("cand-{seq}.csv"));
    rebuild_csv_candidate(
        &prepared.original_path,
        &path,
        rows,
        &CsvReadOptions::default(),
    )
    .map_err(|e| e.to_string())?;
    let run_id = compare_path(prepared, &path)?;
    let verdict = judge_run_target(&prepared.project_dir, &run_id, &prepared.target)
        .map_err(|e| e.to_string())?;
    let reason = if verdict.reason.trim().is_empty() {
        default_verdict_reason(verdict.kind)
    } else {
        verdict.reason
    };
    Ok((verdict.kind, reason, path))
}

fn compare_path(prepared: &PreparedReduce, input: &Path) -> Result<String, String> {
    let result = run_dual_import_compare(&DualImportCompareRequest {
        project_dir: prepared.project_dir.clone(),
        input_path: input.to_path_buf(),
        seed_path: prepared.seed_path.clone(),
        left_adapter: prepared.left_adapter.clone(),
        right_adapter: prepared.right_adapter.clone(),
        contract_path: None,
        profile_id: Some(prepared.profile_id.clone()),
        profile_revision: Some(prepared.profile_revision),
        baseline_label: "baseline-A".into(),
        candidate_label: "candidate-B".into(),
        request_reduce: false,
        timeout_ms: prepared.budget.side_timeout_ms,
    })
    .map_err(|err| err.summary)?;
    Ok(result.manifest.run_id)
}

fn load_compare_manifest(project_dir: &Path, run_id: &str) -> Result<CompareManifest, String> {
    let path = project_dir
        .join("runs")
        .join(run_id)
        .join("compare_manifest.json");
    if !path.is_file() {
        return Err("运行尚未完成比较，不能约简".into());
    }
    let bytes = fs::read(path).map_err(|e| e.to_string())?;
    serde_json::from_slice(&bytes).map_err(|e| e.to_string())
}

fn csv_logical_rows(path: &Path, options: &CsvReadOptions) -> Result<Vec<u64>, String> {
    let mut reader =
        CsvStreamReader::open_path(path, options.clone()).map_err(|e| e.to_string())?;
    let mut rows = Vec::new();
    while let Some(row) = reader.next_row().map_err(|e| e.to_string())? {
        rows.push(row.logical_row);
    }
    Ok(rows)
}

fn diff_signature(project_dir: &Path, run_id: &str) -> Result<Vec<String>, String> {
    let diffs_db = project_dir.join("runs").join(run_id).join("diffs.sqlite");
    if !diffs_db.is_file() {
        return Ok(Vec::new());
    }
    let mut items = DiffStore::open(&diffs_db)
        .map_err(|e| e.to_string())?
        .list_all_diff_items(run_id)
        .map_err(|e| e.to_string())?;
    items.sort_by_key(signature_key);
    Ok(items.iter().map(signature_key).collect())
}

fn signature_key(item: &DiffItem) -> String {
    format!(
        "{:?}|{}|{}|{}|{}",
        item.kind,
        item.key_token,
        item.field.as_deref().unwrap_or(""),
        item.left_canonical_value.as_deref().unwrap_or(""),
        item.right_canonical_value.as_deref().unwrap_or("")
    )
}

fn persist_view_state(work_dir: &Path, state: &ReduceViewState) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(state).map_err(|e| e.to_string())?;
    fs::write(work_dir.join("reduce_state.json"), bytes).map_err(|e| e.to_string())
}

pub fn compute_removed_ranges(previous: &[u64], candidate: &[u64]) -> Vec<String> {
    let kept: BTreeSet<u64> = candidate.iter().copied().collect();
    let removed: Vec<u64> = previous
        .iter()
        .copied()
        .filter(|row| !kept.contains(row))
        .collect();
    if removed.is_empty() {
        return vec!["无删行".into()];
    }
    let mut ranges = Vec::new();
    let mut start = removed[0];
    let mut end = removed[0];
    for row in removed.into_iter().skip(1) {
        if row == end + 1 {
            end = row;
        } else {
            ranges.push(format_range(start, end));
            start = row;
            end = row;
        }
    }
    ranges.push(format_range(start, end));
    ranges
}

fn format_range(start: u64, end: u64) -> String {
    if start == end {
        format!("第 {start} 行")
    } else {
        format!("第 {start}-{end} 行")
    }
}

fn verdict_code(kind: CandidateVerdictKind) -> &'static str {
    match kind {
        CandidateVerdictKind::Hit => "hit",
        CandidateVerdictKind::Miss => "miss",
        CandidateVerdictKind::Unknown => "unknown",
    }
}

fn verdict_label(kind: CandidateVerdictKind) -> &'static str {
    match kind {
        CandidateVerdictKind::Hit => "命中",
        CandidateVerdictKind::Miss => "未命中",
        CandidateVerdictKind::Unknown => "未知",
    }
}

fn default_verdict_reason(kind: CandidateVerdictKind) -> String {
    match kind {
        CandidateVerdictKind::Hit => "命中冻结组合目标".into(),
        CandidateVerdictKind::Miss => "候选未触发全部冻结目标".into(),
        CandidateVerdictKind::Unknown => "执行异常或超时，记为未知".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::progress::Journal;
    use datarepro_core::contract::{EnvelopeRequest, NegotiatedVersion, ProtocolVersion};
    use std::sync::MutexGuard;
    use tauri::ipc::Channel;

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
            let dir = std::env::temp_dir().join(format!("datarepro-red-{}", uuid::Uuid::new_v4()));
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

    fn setup_s1_frozen_target(bridge: &mut Bridge) {
        exec(bridge, "start_diff_trial", json!({})).unwrap();
        crate::diff_workbench::run_s1_compare_for_test(bridge).unwrap();
        let all = exec(bridge, "load_diff_workbench", json!({"page_size": 20})).unwrap();
        let items = all["items"].as_array().unwrap();
        let missing = items
            .iter()
            .find(|item| item["kind"] == "missing" && item["key"] == "00123")
            .unwrap();
        let amount = items
            .iter()
            .find(|item| {
                item["kind"] == "modified" && item["key"] == "123" && item["field"] == "amount"
            })
            .unwrap();
        exec(
            bridge,
            "select_diff",
            json!({"diff_id": missing["diff_id"], "selected": true}),
        )
        .unwrap();
        exec(
            bridge,
            "select_diff",
            json!({"diff_id": amount["diff_id"], "selected": true}),
        )
        .unwrap();
        exec(bridge, "start_replay", json!({})).unwrap();
    }

    #[test]
    fn dedup_seq_and_monotonic_best_curve() {
        let mut bridge = Bridge::new(Journal::open(Path::new(":memory:")).unwrap());
        let run_id = "run_reduce_test";
        bridge.reduce.last_run_id = Some(run_id.into());
        bridge.reduce.runs.insert(
            run_id.into(),
            ReduceViewState {
                run_id: run_id.into(),
                parent_run_id: "run_parent".into(),
                status: "running".into(),
                status_label: "约简运行中".into(),
                stop_reason: None,
                original_rows: 10,
                best_rows_count: 10,
                best_rows: (1..=10).collect(),
                judgments: 0,
                hits: 0,
                misses: 0,
                unknowns: 0,
                cache_enabled: true,
                cache_hits: 0,
                process_launches: 0,
                max_candidates: 20,
                used_candidates: 0,
                remaining_candidates: 20,
                total_budget_ms: 60_000,
                elapsed_ms: 0,
                remaining_ms: 60_000,
                side_timeout_ms: 30_000,
                timings_ms: ReduceTimings {
                    trial_ms: 0,
                    cache_ms: 0,
                    verify_ms: 0,
                    cleanup_ms: 0,
                    total_ms: 0,
                },
                independently_rechecked: false,
                row_minimal: false,
                stability: None,
                verified_label: "尚未独立复验".into(),
                can_continue: false,
                cancel_requested: false,
                recycle_status: "约简运行中".into(),
                sample_artifact_id: None,
                sample_digest: None,
                last_seq: 0,
                terminal: false,
                curve: Vec::new(),
                candidates: Vec::new(),
                unverified_items: Vec::new(),
                recovered_from_disk: false,
                parent_immutable: true,
                error: None,
            },
        );
        let mk_event = |seq: u64| RunEvent {
            protocol: NegotiatedVersion(ProtocolVersion::v1()),
            run_id: run_id.into(),
            seq,
            stage: "candidate".into(),
            timestamp_utc: "2026-12-25T00:00:00Z".into(),
            event: RunEventKind::CandidateEvaluated,
            payload: json!({}),
        };
        let e2 = mk_event(2);
        // 第 1 次命中 5 行
        apply_candidate_to_state(
            &mut bridge,
            run_id,
            &e2,
            1,
            &[1, 2, 3, 4, 5],
            &["第 6-10 行".into()],
            CandidateVerdictKind::Hit,
            true,
            "命中",
            10,
            false,
            &[1, 2, 3, 4, 5],
            1,
            19,
            10,
            59_990,
            0,
            2,
            10,
            0,
            0,
            0,
            10,
        );
        // F11-T01：重复收到同一序号 2，不重复计数
        apply_candidate_to_state(
            &mut bridge,
            run_id,
            &e2,
            1,
            &[1, 2, 3, 4, 5],
            &["第 6-10 行".into()],
            CandidateVerdictKind::Hit,
            true,
            "重复事件",
            10,
            false,
            &[1, 2, 3, 4, 5],
            1,
            19,
            10,
            59_990,
            0,
            2,
            10,
            0,
            0,
            0,
            10,
        );
        // F11-T02：收到比历史最佳更大的 8 行候选，曲线不反弹
        let e3 = mk_event(3);
        apply_candidate_to_state(
            &mut bridge,
            run_id,
            &e3,
            2,
            &[1, 2, 3, 4, 5, 6, 7, 8],
            &["第 9-10 行".into()],
            CandidateVerdictKind::Hit,
            true,
            "较大候选",
            12,
            false,
            &[1, 2, 3, 4, 5, 6, 7, 8],
            2,
            18,
            22,
            59_978,
            0,
            4,
            22,
            0,
            0,
            0,
            22,
        );
        let state = bridge.reduce.runs.get(run_id).unwrap();
        assert_eq!(state.judgments, 2);
        assert_eq!(state.curve.len(), 2);
        assert_eq!(state.best_rows_count, 5);
        assert_eq!(state.curve[0].best_rows, 5);
        assert_eq!(state.curve[1].best_rows, 5);
        assert_eq!(
            compute_removed_ranges(&[1, 2, 3, 4, 5, 6], &[2, 5]),
            vec!["第 1 行", "第 3-4 行", "第 6 行"]
        );
    }

    #[test]
    fn budget_exhausted_reports_partial_and_unverified_and_rejects_paths() {
        let _iso = Isolated::new();
        let shared = Arc::new(Mutex::new(Bridge::new(
            Journal::open(Path::new(":memory:")).unwrap(),
        )));
        {
            let mut bridge = shared.lock().unwrap();
            setup_s1_frozen_target(&mut bridge);
        }
        let bad_req: EnvelopeRequest = serde_json::from_value(json!({
            "protocol": 1,
            "request_id": "bad-path",
            "operation": "start_reduce",
            "params": {"path": "C:\\secret.csv"},
        }))
        .unwrap();
        assert!(Bridge::start_reduce(&shared, &bad_req, Channel::new(|_| Ok(()))).is_err());

        let req: EnvelopeRequest = serde_json::from_value(json!({
            "protocol": 1,
            "request_id": "reduce-partial",
            "operation": "start_reduce",
            "params": {"max_candidates": 2, "total_budget_ms": 60_000},
        }))
        .unwrap();
        let started = Bridge::start_reduce(&shared, &req, Channel::new(|_| Ok(()))).unwrap();
        let run_id = started.data.unwrap()["run_id"]
            .as_str()
            .unwrap()
            .to_string();

        let mut final_view = Value::Null;
        for _ in 0..400 {
            let view = {
                let mut bridge = shared.lock().unwrap();
                exec(
                    &mut bridge,
                    "load_reduce_progress",
                    json!({"run_id": run_id}),
                )
                .unwrap()
            };
            if view["terminal"] == true {
                final_view = view;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert_eq!(final_view["terminal"], true, "{final_view}");
        assert_eq!(final_view["status"], "partial", "{final_view}");
        assert_eq!(final_view["stop_reason"], "count_exhausted", "{final_view}");
        assert_eq!(final_view["independently_rechecked"], false);
        assert_eq!(final_view["row_minimal"], false);
        assert_eq!(final_view["can_continue"], true);
        assert_eq!(final_view["judgments"], 2);
        let sample_id = final_view["sample_artifact_id"]
            .as_str()
            .unwrap()
            .to_string();
        let mut bridge = shared.lock().unwrap();
        let sample = exec(
            &mut bridge,
            "open_reduce_sample",
            json!({"artifact_id": sample_id}),
        )
        .unwrap();
        assert!(sample["data_row_count"].as_u64().unwrap() >= 1);
        assert!(exec(
            &mut bridge,
            "open_reduce_sample",
            json!({"artifact_id": "unknown-id"}),
        )
        .is_err());
        assert!(exec(
            &mut bridge,
            "open_reduce_sample",
            json!({"path": "C:\\evil.csv"}),
        )
        .is_err());
        let hits = exec(
            &mut bridge,
            "load_reduce_progress",
            json!({"run_id": run_id, "verdict": "hit"}),
        )
        .unwrap();
        let misses = exec(
            &mut bridge,
            "load_reduce_progress",
            json!({"run_id": run_id, "verdict": "miss"}),
        )
        .unwrap();
        assert_eq!(
            hits["candidates"].as_array().unwrap().len()
                + misses["candidates"].as_array().unwrap().len(),
            2
        );
        assert!(exec(
            &mut bridge,
            "load_reduce_progress",
            json!({"run_id": run_id, "verdict": "bad"}),
        )
        .is_err());
    }

    #[test]
    fn timeout_budget_stops_partial_without_independent_recheck() {
        let _iso = Isolated::new();
        let shared = Arc::new(Mutex::new(Bridge::new(
            Journal::open(Path::new(":memory:")).unwrap(),
        )));
        {
            let mut bridge = shared.lock().unwrap();
            setup_s1_frozen_target(&mut bridge);
        }
        let req: EnvelopeRequest = serde_json::from_value(json!({
            "protocol": 1,
            "request_id": "reduce-timeout",
            "operation": "start_reduce",
            "params": {"max_candidates": 50, "total_budget_ms": 1},
        }))
        .unwrap();
        let started = Bridge::start_reduce(&shared, &req, Channel::new(|_| Ok(()))).unwrap();
        let run_id = started.data.unwrap()["run_id"]
            .as_str()
            .unwrap()
            .to_string();
        let mut final_view = Value::Null;
        for _ in 0..400 {
            let view = {
                let mut bridge = shared.lock().unwrap();
                exec(
                    &mut bridge,
                    "load_reduce_progress",
                    json!({"run_id": run_id}),
                )
                .unwrap()
            };
            if view["terminal"] == true {
                final_view = view;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert_eq!(final_view["terminal"], true, "{final_view}");
        assert_eq!(final_view["status"], "partial", "{final_view}");
        assert_eq!(final_view["stop_reason"], "time_exhausted", "{final_view}");
        assert_eq!(final_view["independently_rechecked"], false);
        assert_eq!(final_view["can_continue"], true);
    }

    #[test]
    fn cancel_duplicate_and_reopen_keeps_last_hit_and_unverified_items() {
        let _iso = Isolated::new();
        let shared = Arc::new(Mutex::new(Bridge::new(
            Journal::open(Path::new(":memory:")).unwrap(),
        )));
        let project_root = {
            let mut bridge = shared.lock().unwrap();
            setup_s1_frozen_target(&mut bridge);
            bridge.session.opened().unwrap().root().to_path_buf()
        };
        let req: EnvelopeRequest = serde_json::from_value(json!({
            "protocol": 1,
            "request_id": "reduce-cancel",
            "operation": "start_reduce",
            "params": {"max_candidates": 50, "total_budget_ms": 60_000},
        }))
        .unwrap();
        let started = Bridge::start_reduce(&shared, &req, Channel::new(|_| Ok(()))).unwrap();
        let run_id = started.data.unwrap()["run_id"]
            .as_str()
            .unwrap()
            .to_string();

        // 连续两次取消，验证重复取消幂等
        let (first_cancel, second_cancel) = {
            let mut bridge = shared.lock().unwrap();
            let first = exec(&mut bridge, "cancel_reduce", json!({"run_id": run_id})).unwrap();
            let second = exec(&mut bridge, "cancel_reduce", json!({"run_id": run_id})).unwrap();
            (first, second)
        };
        assert_eq!(first_cancel["cancel_requested"], true);
        assert_eq!(first_cancel["duplicate_ignored"], false);
        assert_eq!(second_cancel["duplicate_ignored"], true);

        for _ in 0..400 {
            let done = {
                let mut bridge = shared.lock().unwrap();
                exec(
                    &mut bridge,
                    "load_reduce_progress",
                    json!({"run_id": run_id}),
                )
                .unwrap()["terminal"]
                    == true
            };
            if done {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }

        // 用全新 Bridge 重开同一项目（F11-T03）
        let mut reopened = Bridge::new(Journal::open(Path::new(":memory:")).unwrap());
        let dir_id = reopened.register_dir(project_root).unwrap();
        exec(
            &mut reopened,
            "open_project",
            json!({"dir_id": dir_id, "readonly": false}),
        )
        .unwrap();
        let list = exec(&mut reopened, "list_reduce_runs", json!({})).unwrap();
        assert!(list["runs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["run_id"] == run_id));
        let view = exec(
            &mut reopened,
            "reopen_reduce_run",
            json!({"run_id": run_id}),
        )
        .unwrap();
        assert_eq!(view["status"], "cancelled", "{view}");
        assert_eq!(view["recovered_from_disk"], true);
        assert_eq!(view["independently_rechecked"], false);
        assert!(view["best_rows_count"].as_u64().unwrap() >= 1);
        assert!(!view["unverified_items"].as_array().unwrap().is_empty());
        assert!(view["sample_artifact_id"].as_str().is_some());
        assert!(exec(
            &mut reopened,
            "reopen_reduce_run",
            json!({"run_id": "../escape"}),
        )
        .is_err());
    }

    #[test]
    fn forced_interruption_reopen_recovers_and_rejects_mismatched_version() {
        let _iso = Isolated::new();
        let mut bridge = Bridge::new(Journal::open(Path::new(":memory:")).unwrap());
        setup_s1_frozen_target(&mut bridge);
        let project_root = bridge.session.opened().unwrap().root().to_path_buf();
        let parent_compare_run = bridge.session.run.last_run.clone().unwrap();
        let left_ref = bridge.session.run.left.clone().unwrap();
        let right_ref = bridge.session.run.right.clone().unwrap();
        let input_path = bridge.session.run.input.clone().unwrap();
        let seed_path = bridge.session.run.seed.clone().unwrap();

        // 模拟强制中断：只写了 events.jsonl（含重复序号、无 Terminal）和 parent.json，没有 reduce_state.json
        let run_id = "run_reduce_forced_crash";
        let run_dir = project_root.join("runs").join(run_id);
        fs::create_dir_all(&run_dir).unwrap();
        let events_path = run_dir.join("events.jsonl");
        let start_ev = RunEvent {
            protocol: NegotiatedVersion(ProtocolVersion::v1()),
            run_id: run_id.into(),
            seq: 1,
            stage: "start".into(),
            timestamp_utc: "2026-12-25T00:00:00Z".into(),
            event: RunEventKind::Started,
            payload: json!({
                "parent_run_id": parent_compare_run,
                "original_rows": 1000,
                "max_candidates": 20,
                "total_budget_ms": 60000,
            }),
        };
        let cand_ev = RunEvent {
            protocol: NegotiatedVersion(ProtocolVersion::v1()),
            run_id: run_id.into(),
            seq: 2,
            stage: "candidate".into(),
            timestamp_utc: "2026-12-25T00:00:01Z".into(),
            event: RunEventKind::CandidateEvaluated,
            payload: json!({
                "judgment_index": 1,
                "row_count": 2,
                "removed_ranges": ["第 1-43 行", "第 45-798 行", "第 800-1000 行"],
                "verdict": "hit",
                "verdict_label": "命中",
                "accepted": true,
                "reason": "命中冻结组合目标",
                "cost_ms": 50,
                "from_cache": false,
                "used_candidates": 1,
                "remaining_candidates": 19,
            }),
        };
        append_event(&events_path, &start_ev).unwrap();
        append_event(&events_path, &cand_ev).unwrap();
        // 故意追加一条重复序号事件，验证重开幂等去重
        append_event(&events_path, &cand_ev).unwrap();

        let cp_rows = vec![44_u64, 799_u64];
        let cp_path = run_dir.join("checkpoint_best.csv");
        let rebuilt =
            rebuild_csv_candidate(&input_path, &cp_path, &cp_rows, &CsvReadOptions::default())
                .unwrap();
        let mut checkpoint = ReduceCheckpoint::from_best(cp_rows.clone(), Vec::new(), 19, 59_000);
        checkpoint.fingerprint = rebuilt.output_digest;
        save_parent_record(
            &run_dir,
            &ParentReduceRecord {
                run_id: run_id.into(),
                left_build: left_ref.fingerprint.clone(),
                right_build: right_ref.fingerprint.clone(),
                confirmed: true,
                checkpoint,
            },
        )
        .unwrap();
        let parent_digest_before = sha256_file_prefixed(&run_dir.join("parent.json")).unwrap();

        // 全新 Bridge 重开项目并按持久事件恢复（E09）
        let mut reopened = Bridge::new(Journal::open(Path::new(":memory:")).unwrap());
        let dir_id = reopened.register_dir(project_root.clone()).unwrap();
        exec(
            &mut reopened,
            "open_project",
            json!({"dir_id": dir_id, "readonly": false}),
        )
        .unwrap();
        let view = exec(
            &mut reopened,
            "reopen_reduce_run",
            json!({"run_id": run_id}),
        )
        .unwrap();
        assert_eq!(view["status"], "interrupted", "{view}");
        assert_eq!(view["judgments"], 1);
        assert_eq!(view["best_rows_count"], 2);
        assert_eq!(view["independently_rechecked"], false);
        assert_eq!(view["can_continue"], true);
        assert!(!view["unverified_items"].as_array().unwrap().is_empty());

        // 异版本检查点必须被拒绝，且父运行不可改
        let mut wrong_right = right_ref.clone();
        wrong_right.fingerprint =
            "sha256:0000000000000000000000000000000000000000000000000000000000000000".into();
        reopened.session.run.left = Some(left_ref.clone());
        reopened.session.run.right = Some(wrong_right);
        reopened.session.run.input = Some(input_path.clone());
        reopened.session.run.seed = Some(seed_path.clone());
        let mismatch = exec(
            &mut reopened,
            "resume_reduce_from_checkpoint",
            json!({"parent_reduce_run_id": run_id}),
        )
        .unwrap_err();
        assert!(mismatch.contains("构建已变化"), "{mismatch}");

        // 同版本恢复建立新子任务，且父运行 parent.json 字节完全未变
        reopened.session.run.right = Some(right_ref);
        let child = exec(
            &mut reopened,
            "resume_reduce_from_checkpoint",
            json!({"parent_reduce_run_id": run_id}),
        )
        .unwrap();
        assert_eq!(child["parent_digest_unchanged"], true);
        assert!(child["child_run_id"]
            .as_str()
            .unwrap()
            .starts_with("run_reduce_child_"));
        let parent_digest_after = sha256_file_prefixed(&run_dir.join("parent.json")).unwrap();
        assert_eq!(parent_digest_before, parent_digest_after);
    }
}
