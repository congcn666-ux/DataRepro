use crate::bridge::Bridge;
use crate::run_center::find_sample_bin;
use datarepro_core::case_expect::{s1_required_positives, BaselineConfirmation, CaseDraftKind};
use datarepro_core::case_verify::{
    CombinedVerifyConclusion, FullVerifyConclusion, QuickVerifyConclusion,
};
use datarepro_core::diff::DiffKind;
use datarepro_core::project::{ProjectMode, RetentionPolicy};
use datarepro_core::tabular::CsvReadOptions;
use datarepro_core::ADAPTER_PROTOCOL_VERSION;
use datarepro_infra::adapter_registry::{
    AdapterFormat, AdapterRef, AdapterRegistry, AdapterSpec, Registration,
};
use datarepro_infra::candidate_rebuild::rebuild_csv_candidate;
use datarepro_infra::case_expect::{
    extract_and_freeze_case_expectation, ExtractCaseExpectationRequest,
};
use datarepro_infra::case_pack::{load_case_pack, write_case_pack, WriteCasePackRequest};
use datarepro_infra::case_publish::{publish_case_pack, PublishCaseRequest};
use datarepro_infra::case_verify::{
    run_full_verify, run_quick_verify, FullVerifyRequest, QuickVerifyRequest,
};
use datarepro_infra::diff_store::DiffStore;
use datarepro_infra::dual_compare::{run_dual_import_compare, DualImportCompareRequest};
use datarepro_infra::hash::sha256_file_prefixed;
use datarepro_infra::project_store::ProjectStore;
use datarepro_infra::target_store::freeze_run_target;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::PathBuf,
};

const SEED_BYTES: &[u8] = b"datarepro-desktop-seed";
const S1_INPUT: &str = include_str!("../../../tests/fixtures/synthetic/s1/s1_input.csv");
const S1_CONTRACT: &str = r#"{
  "protocol": 1,
  "input_mapping": {"sku":"sku","product_name":"product_name","qty":"qty","unit_price":"unit_price","amount":"amount","updated_at":"updated_at"},
  "left_mapping": {"sku":"sku","product_name":"product_name","qty":"qty","unit_price":"unit_price","amount":"amount","updated_at":"updated_at"},
  "right_mapping": {"sku":"sku","product_name":"product_name","qty":"qty","unit_price":"unit_price","amount":"amount","updated_at":"updated_at"},
  "fields": [
    {"canonical_name":"sku","field_type":"text"},
    {"canonical_name":"product_name","field_type":"text"},
    {"canonical_name":"qty","field_type":"integer"},
    {"canonical_name":"unit_price","field_type":"decimal","decimal":{"scale":2,"rounding":"half_up"}},
    {"canonical_name":"amount","field_type":"decimal","decimal":{"scale":2,"rounding":"half_up"}},
    {"canonical_name":"updated_at","field_type":"text"}
  ],
  "business_keys": ["sku"],
  "ignored_fields": [{"field":"updated_at","reason":"S1 同步时间戳允许忽略"}],
  "allowed_changes": []
}"#;
const DEFAULT_VERIFY_TIMEOUT_MS: u64 = 30_000;

#[derive(Clone)]
pub struct CandidateEntry {
    pub key: String,
    pub label: String,
    pub reference: AdapterRef,
}

#[derive(Default)]
pub struct CaseLibraryState {
    pub verified_sample_path: Option<PathBuf>,
    pub verified_parent_run_id: Option<String>,
    pub original_path: Option<PathBuf>,
    pub original_cleared: bool,
    pub trial_original_backup: Option<PathBuf>,
    pub baseline_adapter: Option<AdapterRef>,
    pub defect_adapter: Option<AdapterRef>,
    pub candidates: BTreeMap<String, CandidateEntry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SaveCaseParams {
    #[serde(default)]
    case_id: Option<String>,
    #[serde(default)]
    confirmation_note: Option<String>,
    #[serde(default)]
    reduce_run_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VerifyCaseParams {
    case_id: String,
    candidate_key: String,
    #[serde(default)]
    mode: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BindOriginalParams {
    action: String,
    #[serde(default)]
    artifact_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RegisterCandidateParams {
    artifact_id: String,
    label: String,
    alias: String,
    build_id: String,
}

pub fn handle(bridge: &mut Bridge, operation: &str, params: &Value) -> Result<Value, String> {
    match operation {
        "start_case_trial" => {
            reject_extra(params, "案例试用入口不接受路径参数")?;
            start_case_trial(bridge)
        }
        "load_case_library" => {
            reject_extra(params, "加载案例库不接受路径参数")?;
            load_case_library(bridge)
        }
        "save_verified_case" => save_verified_case(bridge, params),
        "bind_case_original" => bind_case_original(bridge, params),
        "register_case_candidate" => register_case_candidate(bridge, params),
        "verify_case" => verify_case(bridge, params),
        _ => Err("未登记的桌面操作".into()),
    }
}

fn reject_extra(params: &Value, message: &str) -> Result<(), String> {
    reject_paths(params, message)?;
    if params.as_object().is_none_or(|p| !p.is_empty()) {
        return Err(message.into());
    }
    Ok(())
}

fn reject_paths(params: &Value, message: &str) -> Result<(), String> {
    let obj = params.as_object().ok_or(message)?;
    if obj.keys().any(|key| {
        matches!(
            key.as_str(),
            "path"
                | "file"
                | "dir"
                | "input"
                | "seed"
                | "executable"
                | "original_path"
                | "pack_dir"
        )
    }) {
        return Err(message.into());
    }
    Ok(())
}

fn validate_case_id(case_id: &str) -> Result<(), String> {
    if case_id.is_empty()
        || case_id.len() > 64
        || !case_id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
    {
        return Err("无效的案例标识".into());
    }
    Ok(())
}

fn register_builtin_adapter(alias: &str, bin: &str) -> Result<Registration, String> {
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

fn start_case_trial(bridge: &mut Bridge) -> Result<Value, String> {
    fs::create_dir_all(&bridge.trial_root).map_err(|e| e.to_string())?;
    let root = bridge
        .trial_root
        .join(format!("case-trial-{}", uuid::Uuid::new_v4().simple()));
    let (store, meta) = ProjectStore::create(
        &root,
        "案例修复试用",
        ProjectMode::DualImport,
        RetentionPolicy::WorkSession,
    )
    .map_err(|e| e.to_string())?;
    let work = store.root().join("work");
    let input = work.join("s1_input.csv");
    let seed = work.join("seed.dat");
    fs::write(&input, S1_INPUT).map_err(|e| e.to_string())?;
    fs::write(&seed, SEED_BYTES).map_err(|e| e.to_string())?;
    store
        .register_input_file(&input, "text/csv", None, Some("utf-8"))
        .map_err(|e| e.to_string())?;
    drop(store);

    bridge.session.open(&root, false)?;
    bridge.session.mark_trial();
    let parsed_contract: datarepro_core::rules::CompareContract =
        serde_json::from_str(S1_CONTRACT).map_err(|e| e.to_string())?;
    let compiled = datarepro_core::rules::compile_contract(&parsed_contract)
        .map_err(|errs| format!("规则编译失败: {}", errs.len()))?;
    let draft = bridge
        .session
        .writable_mut()?
        .save_profile_draft(
            None,
            "S1 案例规则",
            None,
            None,
            &compiled.canonical_json,
            "案例试用",
        )
        .map_err(|e| e.to_string())?;
    let rev = bridge
        .session
        .writable_mut()?
        .freeze_profile_revision(&draft.draft_id, None)
        .map_err(|e| e.to_string())?;

    let left = register_builtin_adapter("sample-a", "datarepro-sample-adapter-a")?;
    let right_b = register_builtin_adapter("sample-b", "datarepro-sample-adapter-b")?;
    let fixed_c = register_builtin_adapter("sample-c", "datarepro-sample-adapter-c")?;
    let partial_c =
        register_builtin_adapter("sample-c-new-error", "datarepro-sample-adapter-new-error")?;
    let empty_c = register_builtin_adapter("sample-c-empty", "datarepro-sample-adapter-empty")?;

    let input_canon = input.canonicalize().map_err(|e| e.to_string())?;
    let seed_canon = seed.canonicalize().map_err(|e| e.to_string())?;

    let compared = run_dual_import_compare(&DualImportCompareRequest {
        project_dir: root.clone(),
        input_path: input_canon.clone(),
        seed_path: seed_canon.clone(),
        left_adapter: left.reference.clone(),
        right_adapter: right_b.reference.clone(),
        contract_path: None,
        profile_id: Some(rev.profile_id),
        profile_revision: Some(rev.revision),
        baseline_label: "sample-a".into(),
        candidate_label: "sample-b".into(),
        request_reduce: false,
        timeout_ms: DEFAULT_VERIFY_TIMEOUT_MS,
    })
    .map_err(|e| e.summary)?;

    let parent_run_id = compared.manifest.run_id.clone();
    let diffs_db = root.join("runs").join(&parent_run_id).join("diffs.sqlite");
    let items = DiffStore::open(&diffs_db)
        .map_err(|e| e.to_string())?
        .list_all_diff_items(&parent_run_id)
        .map_err(|e| e.to_string())?;
    let mut selected_ids = Vec::new();
    for item in items {
        if (item.kind == DiffKind::Missing && item.key_token.contains("00123"))
            || (item.kind == DiffKind::Modified
                && item.field.as_deref() == Some("amount")
                && item.key_token.ends_with(":123"))
        {
            selected_ids.push(item.diff_id);
        }
    }
    if selected_ids.len() < 2 {
        return Err("案例试用未能锁定 S1 双条件目标".into());
    }
    freeze_run_target(&root, &parent_run_id, &selected_ids).map_err(|e| e.to_string())?;

    // 重建已独立复验的 2 行 S1 精简样本（原第 44 和 799 行）
    let verified_sample = work.join("s1_verified_sample.csv");
    rebuild_csv_candidate(
        &input_canon,
        &verified_sample,
        &[44, 799],
        &CsvReadOptions::default(),
    )
    .map_err(|e| e.to_string())?;

    bridge.session.run.left = Some(left.reference.clone());
    bridge.session.run.right = Some(right_b.reference.clone());
    bridge.session.run.input = Some(input_canon.clone());
    bridge.session.run.seed = Some(seed_canon);
    bridge.session.run.last_run = Some(parent_run_id.clone());

    let mut candidates = BTreeMap::new();
    candidates.insert(
        "defect_b".into(),
        CandidateEntry {
            key: "defect_b".into(),
            label: "缺陷版 B（sample-b）".into(),
            reference: right_b.reference.clone(),
        },
    );
    candidates.insert(
        "fixed_c".into(),
        CandidateEntry {
            key: "fixed_c".into(),
            label: "全修复 C（sample-c）".into(),
            reference: fixed_c.reference,
        },
    );
    candidates.insert(
        "partial_c".into(),
        CandidateEntry {
            key: "partial_c".into(),
            label: "局部修复 C（sample-c-new-error）".into(),
            reference: partial_c.reference,
        },
    );
    candidates.insert(
        "empty_c".into(),
        CandidateEntry {
            key: "empty_c".into(),
            label: "空导入 C（sample-c-empty）".into(),
            reference: empty_c.reference,
        },
    );

    bridge.cases = CaseLibraryState {
        verified_sample_path: Some(verified_sample),
        verified_parent_run_id: Some(parent_run_id),
        original_path: Some(input_canon.clone()),
        original_cleared: false,
        trial_original_backup: Some(input_canon),
        baseline_adapter: Some(left.reference),
        defect_adapter: Some(right_b.reference),
        candidates,
    };

    Ok(json!({
        "project_id": meta.project_id,
        "name": meta.name,
        "mode": meta.mode,
        "trial": true,
    }))
}

fn ensure_builtin_candidates(bridge: &mut Bridge) {
    if bridge.cases.baseline_adapter.is_none() {
        bridge.cases.baseline_adapter = bridge.session.run.left.clone();
    }
    if bridge.cases.defect_adapter.is_none() {
        bridge.cases.defect_adapter = bridge.session.run.right.clone();
    }
    if bridge.cases.original_path.is_none() && !bridge.cases.original_cleared {
        bridge.cases.original_path = bridge.session.run.input.clone();
    }
    if !bridge.cases.candidates.contains_key("defect_b") {
        if let Some(ref right) = bridge.cases.defect_adapter {
            bridge.cases.candidates.insert(
                "defect_b".into(),
                CandidateEntry {
                    key: "defect_b".into(),
                    label: format!("缺陷版 B（{}）", right.alias),
                    reference: right.clone(),
                },
            );
        }
    }
    for (key, label, alias, bin) in [
        (
            "fixed_c",
            "全修复 C（sample-c）",
            "sample-c",
            "datarepro-sample-adapter-c",
        ),
        (
            "partial_c",
            "局部修复 C（sample-c-new-error）",
            "sample-c-new-error",
            "datarepro-sample-adapter-new-error",
        ),
        (
            "empty_c",
            "空导入 C（sample-c-empty）",
            "sample-c-empty",
            "datarepro-sample-adapter-empty",
        ),
    ] {
        if !bridge.cases.candidates.contains_key(key) {
            if let Ok(reg) = register_builtin_adapter(alias, bin) {
                bridge.cases.candidates.insert(
                    key.into(),
                    CandidateEntry {
                        key: key.into(),
                        label: label.into(),
                        reference: reg.reference,
                    },
                );
            }
        }
    }
}

fn load_case_library(bridge: &mut Bridge) -> Result<Value, String> {
    let project_dir = bridge.session.opened()?.root().to_path_buf();
    ensure_builtin_candidates(bridge);
    let cases_dir = project_dir.join("cases");
    let mut cases = Vec::new();
    if cases_dir.is_dir() {
        let mut names: Vec<String> = fs::read_dir(&cases_dir)
            .map_err(|e| e.to_string())?
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.path().is_dir())
            .filter_map(|entry| entry.file_name().to_str().map(str::to_string))
            .collect();
        names.sort();
        for name in names {
            let dir = cases_dir.join(&name);
            match load_case_pack(&dir, None, None) {
                Ok(loaded) => {
                    cases.push(json!({
                        "case_id": loaded.manifest.case_id,
                        "sample_digest": loaded.manifest.sample_digest,
                        "positive_count": loaded.manifest.positives.len(),
                        "forbidden_count": loaded.manifest.forbidden.conditions.len(),
                        "left_alias": loaded.manifest.left_adapter.alias,
                        "right_alias": loaded.manifest.right_adapter.alias,
                        "valid": true,
                    }));
                }
                Err(err) => {
                    cases.push(json!({
                        "case_id": name,
                        "valid": false,
                        "error": err.to_string(),
                    }));
                }
            }
        }
    }

    let original_present = bridge
        .cases
        .original_path
        .as_ref()
        .is_some_and(|p| p.is_file());
    let original_name = bridge
        .cases
        .original_path
        .as_ref()
        .filter(|p| p.is_file())
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .map(str::to_string);
    let original_digest = bridge
        .cases
        .original_path
        .as_ref()
        .filter(|p| p.is_file())
        .and_then(|p| sha256_file_prefixed(p).ok());

    let candidates: Vec<Value> = bridge
        .cases
        .candidates
        .values()
        .map(|entry| {
            json!({
                "key": entry.key,
                "label": entry.label,
                "alias": entry.reference.alias,
                "fingerprint": entry.reference.fingerprint,
            })
        })
        .collect();

    let can_save_verified = bridge
        .cases
        .verified_sample_path
        .as_ref()
        .is_some_and(|p| p.is_file())
        || bridge.reduce.last_run_id.as_ref().is_some_and(|id| {
            bridge
                .reduce
                .runs
                .get(id)
                .is_some_and(|s| s.independently_rechecked && s.row_minimal)
        });

    Ok(json!({
        "cases": cases,
        "candidates": candidates,
        "original_available": original_present,
        "original_name": original_name,
        "original_digest": original_digest,
        "has_trial_original_backup": bridge.cases.trial_original_backup.is_some(),
        "missing_original_hint": if original_present {
            Value::Null
        } else {
            json!("原件缺失或未绑定，请重新绑定原件；当前仍可执行精简样本快速验证")
        },
        "can_save_verified": can_save_verified,
        "readonly": bridge.session.is_readonly(),
    }))
}

fn save_verified_case(bridge: &mut Bridge, params: &Value) -> Result<Value, String> {
    reject_paths(params, "保存案例不接受路径参数")?;
    let req: SaveCaseParams =
        serde_json::from_value(params.clone()).map_err(|_| "无效保存案例参数")?;
    let store = bridge.session.writable()?;
    let project_dir = store.root().to_path_buf();
    ensure_builtin_candidates(bridge);

    let case_id = req
        .case_id
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| format!("case_{}", &uuid::Uuid::new_v4().simple().to_string()[..8]));
    validate_case_id(&case_id)?;

    let (sample_path, parent_run_id) = if let Some(ref red_id) = req.reduce_run_id {
        let state = bridge
            .reduce
            .runs
            .get(red_id)
            .ok_or("找不到指定的约简任务")?;
        if !state.independently_rechecked || !state.row_minimal {
            return Err("未独立复验稳定的约简样本不能保存为正式回归案例".into());
        }
        let sample_id = state
            .sample_artifact_id
            .as_deref()
            .ok_or("缺少已登记的约简成品样本")?;
        let path = bridge.reduce.sample_path(sample_id)?;
        (path, state.parent_run_id.clone())
    } else if let (Some(sample), Some(parent)) = (
        bridge.cases.verified_sample_path.clone(),
        bridge.cases.verified_parent_run_id.clone(),
    ) {
        (sample, parent)
    } else {
        return Err("没有已独立复验的样本可供保存正式案例".into());
    };

    let left = bridge
        .cases
        .baseline_adapter
        .clone()
        .ok_or("缺少基准适配器 A")?;
    let right = bridge
        .cases
        .defect_adapter
        .clone()
        .ok_or("缺少缺陷适配器 B")?;
    let seed_path = bridge.session.run.seed.clone().ok_or("缺少种子文件")?;

    let stage_root = project_dir
        .join("work")
        .join(format!("case_stage_{}", uuid::Uuid::new_v4().simple()));
    fs::create_dir_all(&stage_root).map_err(|e| e.to_string())?;
    let draft_path = stage_root.join("draft.json");

    let draft = extract_and_freeze_case_expectation(&ExtractCaseExpectationRequest {
        project_dir: project_dir.clone(),
        parent_run_id: parent_run_id.clone(),
        sample_path: sample_path.clone(),
        independently_rechecked: true,
        stable: true,
        confirmation: BaselineConfirmation {
            confirmed: true,
            note: req
                .confirmation_note
                .unwrap_or_else(|| "桌面维护者确认正向预期".into()),
        },
        required_positives: s1_required_positives(),
        left_adapter: left.clone(),
        right_adapter: right.clone(),
        draft_path,
    })
    .map_err(|e| e.to_string())?;
    if draft.kind != CaseDraftKind::Formal {
        return Err(format!("样本未满足正式案例条件：{}", draft.reason));
    }

    let contract_path = stage_root.join("contract.json");
    let run_record = bridge
        .session
        .opened()?
        .get_frozen_run(&parent_run_id)
        .map_err(|e| e.to_string())?;
    let revision = bridge
        .session
        .opened()?
        .get_profile_revision(&run_record.profile_id, run_record.profile_revision)
        .map_err(|e| e.to_string())?;
    fs::write(&contract_path, revision.config_json).map_err(|e| e.to_string())?;

    let pack_dir = stage_root.join("pack");
    let origin_map_dir = project_dir.join("local_origin_maps");
    write_case_pack(&WriteCasePackRequest {
        pack_dir: pack_dir.clone(),
        origin_map_dir,
        origin_map_path: None,
        case_id: case_id.clone(),
        draft,
        sample_path,
        contract_path,
        seed_path,
        left_alias: left.alias.clone(),
        right_alias: right.alias.clone(),
    })
    .map_err(|e| e.to_string())?;

    let publish_dir = project_dir.join("cases").join(&case_id);
    let reverse_work = stage_root.join("reverse_work");
    let report = publish_case_pack(&PublishCaseRequest {
        project_dir,
        pack_dir,
        work_dir: reverse_work,
        publish_dir,
        case_id: case_id.clone(),
        left_adapter: left,
        right_adapter: right,
        timeout_ms: DEFAULT_VERIFY_TIMEOUT_MS,
    })
    .map_err(|e| e.to_string())?;

    Ok(json!({
        "case_id": report.case_id,
        "reverse_run_id": report.reverse_run_id,
        "target_hit": report.target_hit,
        "positive_count": report.positive_count,
        "failed_positive_count": report.failed_positive_count,
    }))
}

fn bind_case_original(bridge: &mut Bridge, params: &Value) -> Result<Value, String> {
    reject_paths(params, "原件绑定只接受已登记制品标识")?;
    let req: BindOriginalParams =
        serde_json::from_value(params.clone()).map_err(|_| "无效原件绑定参数")?;
    match req.action.as_str() {
        "clear" => {
            bridge.cases.original_path = None;
            bridge.cases.original_cleared = true;
            Ok(json!({
                "original_available": false,
                "hint": "原件已移除，可先执行精简样本快速验证或重新绑定原件",
            }))
        }
        "restore_trial" => {
            let backup = bridge
                .cases
                .trial_original_backup
                .clone()
                .ok_or("当前项目没有试用原件备份，请通过选择文件重新绑定")?;
            if !backup.is_file() {
                return Err("试用原件备份已丢失".into());
            }
            bridge.cases.original_path = Some(backup.clone());
            bridge.cases.original_cleared = false;
            Ok(json!({
                "original_available": true,
                "original_name": backup.file_name().and_then(|n| n.to_str()).unwrap_or("s1_input.csv"),
                "original_digest": sha256_file_prefixed(&backup)?,
            }))
        }
        "artifact" => {
            let id = req.artifact_id.as_deref().ok_or("缺少原件制品标识")?;
            let path = bridge.selection_path(id)?;
            bridge.cases.original_path = Some(path.clone());
            bridge.cases.original_cleared = false;
            Ok(json!({
                "original_available": true,
                "original_name": path.file_name().and_then(|n| n.to_str()).unwrap_or("input.csv"),
                "original_digest": sha256_file_prefixed(&path)?,
            }))
        }
        _ => Err("不支持的原件绑定操作".into()),
    }
}

fn register_case_candidate(bridge: &mut Bridge, params: &Value) -> Result<Value, String> {
    reject_paths(params, "登记修复候选不接受路径参数")?;
    let req: RegisterCandidateParams =
        serde_json::from_value(params.clone()).map_err(|_| "无效候选适配器参数")?;
    if bridge.session.is_readonly() {
        return Err("只读项目不能登记候选适配器".into());
    }
    let executable = bridge.adapters.path(&req.artifact_id)?;
    let reg = AdapterRegistry::open_user()
        .map_err(|e| e.to_string())?
        .register(
            AdapterSpec {
                alias: req.alias.clone(),
                protocol: ADAPTER_PROTOCOL_VERSION,
                build_id: req.build_id,
                formats: BTreeSet::from([AdapterFormat::Csv]),
                allowed_env: BTreeSet::new(),
                supports_reset: true,
                supports_trace: true,
            },
            &executable,
            &[],
        )
        .map_err(|e| e.to_string())?;
    let key = format!("custom_{}", uuid::Uuid::new_v4().simple());
    bridge.cases.candidates.insert(
        key.clone(),
        CandidateEntry {
            key: key.clone(),
            label: req.label.clone(),
            reference: reg.reference.clone(),
        },
    );
    Ok(json!({
        "key": key,
        "label": req.label,
        "alias": reg.reference.alias,
        "fingerprint": reg.reference.fingerprint,
    }))
}

fn verify_case(bridge: &mut Bridge, params: &Value) -> Result<Value, String> {
    reject_paths(params, "修复验证不接受路径参数")?;
    let req: VerifyCaseParams =
        serde_json::from_value(params.clone()).map_err(|_| "无效修复验证参数")?;
    validate_case_id(&req.case_id)?;
    let mode = req.mode.as_deref().unwrap_or("full");
    if !matches!(mode, "quick" | "full") {
        return Err("验证模式仅支持 quick 或 full".into());
    }
    let project_dir = bridge.session.opened()?.root().to_path_buf();
    ensure_builtin_candidates(bridge);
    let pack_dir = project_dir.join("cases").join(&req.case_id);
    if !pack_dir.is_dir() {
        return Err("找不到指定的已发布案例".into());
    }
    let baseline = bridge
        .cases
        .baseline_adapter
        .clone()
        .ok_or("缺少基准适配器 A")?;
    let candidate = bridge
        .cases
        .candidates
        .get(&req.candidate_key)
        .cloned()
        .ok_or("找不到指定的候选修复版 C")?;

    if mode == "quick" {
        let report = run_quick_verify(&QuickVerifyRequest {
            project_dir,
            pack_dir,
            baseline_adapter: baseline,
            candidate_adapter: candidate.reference,
            timeout_ms: DEFAULT_VERIFY_TIMEOUT_MS,
        })
        .map_err(|e| e.to_string())?;
        let quick_label = quick_conclusion_label(report.judgment.conclusion);
        let combined_label = if report.judgment.conclusion == QuickVerifyConclusion::QuickPass {
            "快速通过（全量未运行）"
        } else {
            quick_label
        };
        return Ok(json!({
            "case_id": report.case_id,
            "candidate_key": candidate.key,
            "candidate_label": candidate.label,
            "mode": "quick",
            "quick_conclusion": report.judgment.conclusion,
            "quick_label": quick_label,
            "quick_positives_passed": report.judgment.positives_passed,
            "quick_extra_changes": report.judgment.extra_change_count,
            "quick_rule_failures": report.judgment.rule_failure_count,
            "full_scope_executed": false,
            "full_conclusion": "not_run",
            "full_label": "全量未运行（仅执行精简快速验证）",
            "combined_conclusion": if report.judgment.conclusion == QuickVerifyConclusion::QuickPass {
                "quick_pass_only"
            } else {
                "quick_failed"
            },
            "combined_label": combined_label,
            "full_pass": false,
            "other_diff_keys": Vec::<String>::new(),
            "full_extra_changes": 0,
            "full_rule_failures": 0,
            "original_available": bridge.cases.original_path.as_ref().is_some_and(|p| p.is_file()),
            "missing_original_hint": if bridge.cases.original_path.as_ref().is_some_and(|p| p.is_file()) {
                Value::Null
            } else {
                json!("原件缺失，已允许精简快速验证；重新绑定原件后可执行全量验证")
            },
        }));
    }

    let original_path = bridge
        .cases
        .original_path
        .clone()
        .filter(|path| path.is_file());
    let report = run_full_verify(&FullVerifyRequest {
        project_dir,
        pack_dir,
        original_path: original_path.clone(),
        baseline_adapter: baseline,
        candidate_adapter: candidate.reference,
        timeout_ms: DEFAULT_VERIFY_TIMEOUT_MS,
    })
    .map_err(|e| e.to_string())?;

    let quick_label = quick_conclusion_label(report.quick.conclusion);
    let full_label = full_conclusion_label(report.full.conclusion);
    let combined_label = combined_conclusion_label(report.combined.conclusion);

    Ok(json!({
        "case_id": report.case_id,
        "candidate_key": candidate.key,
        "candidate_label": candidate.label,
        "mode": "full",
        "quick_conclusion": report.quick.conclusion,
        "quick_label": quick_label,
        "quick_positives_passed": report.quick.positives_passed,
        "quick_extra_changes": report.quick.extra_change_count,
        "quick_rule_failures": report.quick.rule_failure_count,
        "full_scope_executed": report.full.full_scope_executed,
        "full_conclusion": report.full.conclusion,
        "full_label": full_label,
        "combined_conclusion": report.combined.conclusion,
        "combined_label": combined_label,
        "full_pass": report.combined.full_pass,
        "other_diff_keys": report.new_diff_keys,
        "full_extra_changes": report.full.extra_change_count,
        "full_rule_failures": report.full.rule_failure_count,
        "original_available": original_path.is_some(),
        "missing_original_hint": if original_path.is_some() {
            Value::Null
        } else {
            json!("原件缺失，全量未运行；请重新绑定原件以完成完整验证")
        },
    }))
}

fn quick_conclusion_label(kind: QuickVerifyConclusion) -> &'static str {
    match kind {
        QuickVerifyConclusion::QuickPass => "快速通过",
        QuickVerifyConclusion::OriginalIssueRemains => "原问题仍在",
        QuickVerifyConclusion::TargetGonePositivesFailed => "目标消失但正向预期失败",
        QuickVerifyConclusion::ExtraChanges => "精简样本出现额外变化",
        QuickVerifyConclusion::RuleFailed => "独立规则失败",
        QuickVerifyConclusion::ExecutionFailed => "执行失败",
    }
}

fn full_conclusion_label(kind: FullVerifyConclusion) -> &'static str {
    match kind {
        FullVerifyConclusion::FullItemPass => "全量对照通过",
        FullVerifyConclusion::MissingOriginal => "原件缺失（全量未运行）",
        FullVerifyConclusion::SampleUsedAsOriginal => "原件错用为精简样本",
        FullVerifyConclusion::CommitFailed => "提交未确认",
        FullVerifyConclusion::ExecutionFailed => "全量执行失败",
        FullVerifyConclusion::OriginalIssueRemains => "全量原问题仍在",
        FullVerifyConclusion::BothWrong => "两版同错",
        FullVerifyConclusion::NewErrors => "全量发现新错误",
        FullVerifyConclusion::TargetGonePositivesFailed => "全量正向预期失败",
        FullVerifyConclusion::RuleFailed => "全量独立规则失败",
    }
}

fn combined_conclusion_label(kind: CombinedVerifyConclusion) -> &'static str {
    match kind {
        CombinedVerifyConclusion::FullPass => "完整回归通过",
        CombinedVerifyConclusion::QuickPassOnly | CombinedVerifyConclusion::MissingOriginal => {
            "快速通过（全量未运行）"
        }
        CombinedVerifyConclusion::SampleUsedAsOriginal => "原件错用为精简样本（未通过）",
        CombinedVerifyConclusion::OriginalIssueRemains => "原问题仍在",
        CombinedVerifyConclusion::NewErrors => "全量发现新错误（精简通过但原表失败）",
        CombinedVerifyConclusion::BothWrong => "两版同错",
        CombinedVerifyConclusion::TargetGonePositivesFailed => "目标消失但正向预期失败",
        CombinedVerifyConclusion::ExtraChanges => "精简样本出现额外变化",
        CombinedVerifyConclusion::RuleFailed => "独立规则失败",
        CombinedVerifyConclusion::CommitFailed => "提交未确认",
        CombinedVerifyConclusion::ExecutionFailed => "执行失败",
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
            let dir = std::env::temp_dir().join(format!("datarepro-case-{}", uuid::Uuid::new_v4()));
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
    fn save_case_and_verify_b_full_c_partial_c_and_missing_original() {
        let _iso = Isolated::new();
        let mut bridge = Bridge::new(Journal::open(Path::new(":memory:")).unwrap());
        exec(&mut bridge, "start_case_trial", json!({})).unwrap();
        assert!(exec(
            &mut bridge,
            "save_verified_case",
            json!({"path": "C:\\evil.csv"}),
        )
        .is_err());

        let saved = exec(
            &mut bridge,
            "save_verified_case",
            json!({"case_id": "s1_case", "confirmation_note": "确认 S1 基准"}),
        )
        .unwrap();
        assert_eq!(saved["case_id"], "s1_case");
        assert_eq!(saved["target_hit"], true);

        let lib = exec(&mut bridge, "load_case_library", json!({})).unwrap();
        assert_eq!(lib["cases"].as_array().unwrap().len(), 1);
        assert_eq!(lib["original_available"], true);

        // 1. 缺陷版 B -> 原问题仍在
        let res_b = exec(
            &mut bridge,
            "verify_case",
            json!({"case_id": "s1_case", "candidate_key": "defect_b", "mode": "full"}),
        )
        .unwrap();
        assert_eq!(
            res_b["combined_conclusion"], "original_issue_remains",
            "{res_b}"
        );
        assert_eq!(res_b["full_pass"], false);

        // 2. 全修复 C -> 完整回归通过
        let res_c = exec(
            &mut bridge,
            "verify_case",
            json!({"case_id": "s1_case", "candidate_key": "fixed_c", "mode": "full"}),
        )
        .unwrap();
        assert_eq!(res_c["combined_conclusion"], "full_pass", "{res_c}");
        assert_eq!(res_c["combined_label"], "完整回归通过");
        assert_eq!(res_c["full_pass"], true);

        // 3. 局部修复 C -> 精简快速通过，但全量发现新错误并列出其他差异键
        let res_partial = exec(
            &mut bridge,
            "verify_case",
            json!({"case_id": "s1_case", "candidate_key": "partial_c", "mode": "full"}),
        )
        .unwrap();
        assert_eq!(
            res_partial["quick_conclusion"], "quick_pass",
            "{res_partial}"
        );
        assert_eq!(
            res_partial["full_conclusion"], "new_errors",
            "{res_partial}"
        );
        assert_eq!(
            res_partial["combined_conclusion"], "new_errors",
            "{res_partial}"
        );
        assert_eq!(res_partial["full_pass"], false);
        assert!(
            !res_partial["other_diff_keys"]
                .as_array()
                .unwrap()
                .is_empty(),
            "{res_partial}"
        );

        // 4. 缺原件 -> 引导重新绑定并允许快速验证，快速通过绝不出现“完整通过”标签
        let cleared = exec(
            &mut bridge,
            "bind_case_original",
            json!({"action": "clear"}),
        )
        .unwrap();
        assert_eq!(cleared["original_available"], false);
        let quick_only = exec(
            &mut bridge,
            "verify_case",
            json!({"case_id": "s1_case", "candidate_key": "fixed_c", "mode": "quick"}),
        )
        .unwrap();
        assert_eq!(quick_only["quick_conclusion"], "quick_pass", "{quick_only}");
        assert_eq!(quick_only["full_pass"], false);
        assert!(!quick_only["combined_label"]
            .as_str()
            .unwrap()
            .contains("完整通过"));
        assert!(!quick_only["combined_label"]
            .as_str()
            .unwrap()
            .contains("完整回归通过"));

        let missing_full = exec(
            &mut bridge,
            "verify_case",
            json!({"case_id": "s1_case", "candidate_key": "fixed_c", "mode": "full"}),
        )
        .unwrap();
        assert_eq!(
            missing_full["full_conclusion"], "missing_original",
            "{missing_full}"
        );
        assert_eq!(missing_full["full_pass"], false);
        assert!(missing_full["missing_original_hint"].as_str().is_some());

        // 重绑原件后恢复完整验证
        exec(
            &mut bridge,
            "bind_case_original",
            json!({"action": "restore_trial"}),
        )
        .unwrap();
        let restored = exec(
            &mut bridge,
            "verify_case",
            json!({"case_id": "s1_case", "candidate_key": "fixed_c", "mode": "full"}),
        )
        .unwrap();
        assert_eq!(restored["full_pass"], true);
    }
}
