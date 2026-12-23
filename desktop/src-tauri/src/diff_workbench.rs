use crate::bridge::Bridge;
use crate::project::Session;
use crate::run_center::find_sample_bin;
use datarepro_core::diff::{DiffItem, DiffKind};
use datarepro_core::project::{ProjectMode, RetentionPolicy};
use datarepro_core::rules::{compile_contract, CompareContract};
use datarepro_core::source_trace::SourceConfidence;
use datarepro_core::tabular::CsvReadOptions;
use datarepro_core::target::freeze_target;
use datarepro_core::ADAPTER_PROTOCOL_VERSION;
use datarepro_infra::adapter_registry::{
    AdapterFormat, AdapterRegistry, AdapterSpec, Registration,
};
use datarepro_infra::compare_service::{run_snapshot_compare, SnapshotCompareRequest};
use datarepro_infra::diff_store::{DiffQueryFilter, DiffStore};
use datarepro_infra::project_store::ProjectStore;
use datarepro_infra::snapshot_store::SnapshotStore;
use datarepro_infra::source_trace::{index_csv_input_keys, trace_stored_record};
use datarepro_infra::target_store::freeze_run_target;
use serde_json::{json, Value};
use std::{
    collections::{BTreeSet, HashSet},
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
const VALUE_CONTRACT: &str = r#"{
  "protocol": 1,
  "input_mapping": {"sku":"sku","note":"note","qty":"qty"},
  "left_mapping": {"sku":"sku","note":"note","qty":"qty"},
  "right_mapping": {"sku":"sku","note":"note","qty":"qty"},
  "fields": [
    {"canonical_name":"sku","field_type":"text"},
    {"canonical_name":"note","field_type":"text","null_markers":["NULL"]},
    {"canonical_name":"qty","field_type":"integer"}
  ],
  "business_keys": ["sku"],
  "ignored_fields": [],
  "allowed_changes": []
}"#;
const VALUE_LEFT: &str = "sku,note,qty\nkeep,same,1\nempty,,0\nnil,NULL,2\nzero,z,0\ngone,x,3\n";
const VALUE_RIGHT: &str = "sku,note,qty\nkeep,same,1\nempty,changed,0\nnil,,2\nzero,z,1\nnew,y,4\n";
const AMBIG_CONTRACT: &str = r#"{
  "protocol": 1,
  "input_mapping": {"sku":"sku","amount":"amount"},
  "left_mapping": {"sku":"sku","amount":"amount"},
  "right_mapping": {"sku":"sku","amount":"amount"},
  "fields": [
    {"canonical_name":"sku","field_type":"text"},
    {"canonical_name":"amount","field_type":"integer"}
  ],
  "business_keys": ["sku"],
  "ignored_fields": [],
  "allowed_changes": []
}"#;
const AMBIG_LEFT: &str = "sku,amount\ndup,1\ndup,2\nok,3\n";
const AMBIG_RIGHT: &str = "sku,amount\ndup,1\nok,4\n";
const WORKBENCH_PAGE_SIZE: usize = 2;

#[derive(Default)]
pub struct WorkbenchState {
    pub selected: BTreeSet<String>,
    pub input_path: Option<PathBuf>,
    pub left_path: Option<PathBuf>,
    pub right_path: Option<PathBuf>,
}

pub fn handle(bridge: &mut Bridge, operation: &str, params: &Value) -> Result<Value, String> {
    match operation {
        "start_diff_trial" => {
            reject_extra(params, "差异试用入口不接受路径参数")?;
            start_diff_trial(bridge)
        }
        "start_snapshot_diff_trial" => {
            reject_extra(params, "快照差异试用入口不接受路径参数")?;
            start_snapshot_trial(
                bridge,
                "快照差异试用",
                VALUE_CONTRACT,
                VALUE_LEFT,
                VALUE_RIGHT,
            )
        }
        "start_ambiguous_diff_trial" => {
            reject_extra(params, "歧义差异试用入口不接受路径参数")?;
            start_snapshot_trial(
                bridge,
                "歧义差异试用",
                AMBIG_CONTRACT,
                AMBIG_LEFT,
                AMBIG_RIGHT,
            )
        }
        "load_diff_workbench" => load_diff_workbench(bridge, params),
        "select_diff" => select_diff(bridge, params),
        "preview_diff_target" => {
            reject_extra(params, "目标预览不接受路径参数")?;
            preview_diff_target(bridge)
        }
        "load_diff_evidence" => load_diff_evidence(bridge, params),
        "start_replay" => {
            reject_extra(params, "重放入口不接受路径参数")?;
            start_replay(bridge)
        }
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
            "path" | "executable" | "seed" | "input" | "dir" | "left" | "right"
        )
    }) {
        return Err(message.into());
    }
    Ok(())
}

fn start_diff_trial(bridge: &mut Bridge) -> Result<Value, String> {
    fs::create_dir_all(&bridge.trial_root).map_err(|e| e.to_string())?;
    let root = bridge
        .trial_root
        .join(format!("diff-trial-{}", uuid::Uuid::new_v4().simple()));
    let (store, meta) = ProjectStore::create(
        &root,
        "差异试用",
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
    freeze_contract(&mut bridge.session, S1_CONTRACT, "差异试用")?;
    let left = register_sample("sample-a", "datarepro-sample-adapter-a")?;
    let right = register_sample("sample-b", "datarepro-sample-adapter-b")?;
    bridge.session.run.left = Some(left.reference);
    bridge.session.run.right = Some(right.reference);
    let input = input.canonicalize().map_err(|e| e.to_string())?;
    bridge.session.run.input = Some(input.clone());
    bridge.session.run.seed = Some(seed.canonicalize().map_err(|e| e.to_string())?);
    bridge.workbench = WorkbenchState {
        input_path: Some(input),
        ..WorkbenchState::default()
    };
    Ok(json!({
        "project_id": meta.project_id,
        "name": meta.name,
        "mode": meta.mode,
        "trial": true,
        "page_size": WORKBENCH_PAGE_SIZE,
    }))
}

fn start_snapshot_trial(
    bridge: &mut Bridge,
    name: &str,
    contract: &str,
    left_csv: &str,
    right_csv: &str,
) -> Result<Value, String> {
    fs::create_dir_all(&bridge.trial_root).map_err(|e| e.to_string())?;
    let root = bridge
        .trial_root
        .join(format!("snap-diff-{}", uuid::Uuid::new_v4().simple()));
    let (store, meta) = ProjectStore::create(
        &root,
        name,
        ProjectMode::SnapshotOnly,
        RetentionPolicy::WorkSession,
    )
    .map_err(|e| e.to_string())?;
    let work = store.root().join("work");
    let left = work.join("left.csv");
    let right = work.join("right.csv");
    fs::write(&left, left_csv).map_err(|e| e.to_string())?;
    fs::write(&right, right_csv).map_err(|e| e.to_string())?;
    store
        .register_input_file(&left, "text/csv", None, Some("utf-8"))
        .map_err(|e| e.to_string())?;
    store
        .register_input_file(&right, "text/csv", None, Some("utf-8"))
        .map_err(|e| e.to_string())?;
    let project_dir = store.root().to_path_buf();
    drop(store);
    bridge.session.open(&root, false)?;
    bridge.session.mark_trial();
    freeze_contract(&mut bridge.session, contract, name)?;
    let latest = bridge
        .session
        .latest_revision()?
        .ok_or("尚未冻结规则修订")?;
    let result = run_snapshot_compare(&SnapshotCompareRequest {
        project_dir,
        left_path: left.clone(),
        right_path: right.clone(),
        contract_path: None,
        profile_id: Some(latest.profile_id),
        profile_revision: Some(latest.revision),
        baseline_label: "左".into(),
        candidate_label: "右".into(),
        request_reduce: false,
        csv_options: CsvReadOptions::default(),
    })
    .map_err(|e| e.summary)?;
    bridge.session.run.last_run = Some(result.manifest.run_id.clone());
    bridge.session.run.last_result = Some(json!({
        "run_id": result.manifest.run_id,
        "status": result.manifest.status,
        "outcome": result.manifest.outcome,
        "total_diff_items": result.manifest.total_diff_items,
        "show_diffs": result.manifest.diffs_db_relative_path.is_some(),
    }));
    bridge.workbench = WorkbenchState {
        left_path: Some(left.canonicalize().map_err(|e| e.to_string())?),
        right_path: Some(right.canonicalize().map_err(|e| e.to_string())?),
        ..WorkbenchState::default()
    };
    Ok(json!({
        "project_id": meta.project_id,
        "name": meta.name,
        "mode": meta.mode,
        "trial": true,
        "run_id": result.manifest.run_id,
        "total_diff_items": result.manifest.total_diff_items,
        "page_size": WORKBENCH_PAGE_SIZE,
    }))
}

fn freeze_contract(session: &mut Session, contract: &str, reason: &str) -> Result<(), String> {
    let draft = session
        .writable_mut()?
        .save_profile_draft(None, "差异规则", None, None, contract, reason)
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
                build_id: format!("{bin}@0.1.0"),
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

fn current_run_id(bridge: &Bridge) -> Result<String, String> {
    bridge
        .session
        .run
        .last_run
        .clone()
        .ok_or_else(|| "尚未完成比较，不能打开差异工作台".into())
}

fn diffs_db(bridge: &Bridge, run_id: &str) -> Result<PathBuf, String> {
    Ok(bridge
        .session
        .opened()?
        .root()
        .join("runs")
        .join(run_id)
        .join("diffs.sqlite"))
}

fn parse_filter(params: &Value) -> Result<(DiffQueryFilter, Option<String>, usize), String> {
    reject_paths(params, "差异查询不接受路径参数")?;
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Params {
        #[serde(default)]
        kinds: Option<Vec<String>>,
        #[serde(default)]
        field: Option<String>,
        #[serde(default)]
        key_query: Option<String>,
        #[serde(default)]
        cursor: Option<String>,
        #[serde(default)]
        page_size: Option<usize>,
    }
    let parsed: Params = serde_json::from_value(params.clone()).map_err(|_| "无效差异筛选")?;
    let kinds = match parsed.kinds {
        Some(list) if !list.is_empty() => Some(
            list.iter()
                .map(|kind| DiffKind::parse(kind))
                .collect::<Result<Vec<_>, _>>()?,
        ),
        _ => None,
    };
    let field = parsed.field.filter(|value| !value.trim().is_empty());
    let key_query = parsed.key_query.filter(|value| !value.trim().is_empty());
    Ok((
        DiffQueryFilter {
            kinds,
            field,
            key_query,
        },
        parsed.cursor.filter(|value| !value.is_empty()),
        parsed.page_size.unwrap_or(WORKBENCH_PAGE_SIZE),
    ))
}

fn load_diff_workbench(bridge: &mut Bridge, params: &Value) -> Result<Value, String> {
    let (filter, cursor, page_size) = parse_filter(params)?;
    let run_id = current_run_id(bridge)?;
    let store = DiffStore::open(diffs_db(bridge, &run_id)?).map_err(|e| e.to_string())?;
    let page = store
        .query_diffs(&run_id, &filter, cursor.as_deref(), Some(page_size))
        .map_err(|e| e.to_string())?;
    let matched = matching_ids(&store, &run_id, &filter)?;
    let hidden_count = bridge
        .workbench
        .selected
        .iter()
        .filter(|id| !matched.contains(*id))
        .count();
    let mode = bridge
        .session
        .opened()?
        .meta()
        .map_err(|e| e.to_string())?
        .mode;
    let items: Vec<Value> = page
        .items
        .iter()
        .map(|item| item_view(item, bridge.workbench.selected.contains(&item.diff_id)))
        .collect();
    Ok(json!({
        "run_id": run_id,
        "mode": mode,
        "page_size": page.page_size,
        "total_matched": page.total_matched,
        "has_more": page.has_more,
        "next_cursor": page.next_cursor,
        "items": items,
        "selected_ids": bridge.workbench.selected.iter().cloned().collect::<Vec<_>>(),
        "selected_count": bridge.workbench.selected.len(),
        "hidden_count": hidden_count,
        "replay_allowed": mode == ProjectMode::DualImport,
        "snapshot_blocks_replay": mode == ProjectMode::SnapshotOnly,
    }))
}

fn matching_ids(
    store: &DiffStore,
    run_id: &str,
    filter: &DiffQueryFilter,
) -> Result<HashSet<String>, String> {
    let mut ids = HashSet::new();
    let mut cursor = None;
    loop {
        let page = store
            .query_diffs(run_id, filter, cursor.as_deref(), Some(500))
            .map_err(|e| e.to_string())?;
        for item in page.items {
            ids.insert(item.diff_id);
        }
        if !page.has_more {
            break;
        }
        cursor = page.next_cursor;
    }
    Ok(ids)
}

fn item_view(item: &DiffItem, selected: bool) -> Value {
    json!({
        "diff_id": item.diff_id,
        "kind": item.kind.as_str(),
        "kind_label": kind_label(item.kind),
        "key": decode_key(&item.key_token),
        "key_token": item.key_token,
        "field": item.field,
        "left_label": value_label(item, true),
        "right_label": value_label(item, false),
        "left_value": item.left_value,
        "right_value": item.right_value,
        "detail": item.detail,
        "selected": selected,
        "replay_blocked": matches!(
            item.kind,
            DiffKind::AmbiguousGroup
                | DiffKind::InvalidKeyLeft
                | DiffKind::InvalidKeyRight
                | DiffKind::AllowedChange
        ),
    })
}

fn kind_label(kind: DiffKind) -> &'static str {
    match kind {
        DiffKind::AmbiguousGroup => "歧义组",
        DiffKind::InvalidKeyLeft => "左侧无效键",
        DiffKind::InvalidKeyRight => "右侧无效键",
        DiffKind::Missing => "缺失",
        DiffKind::Added => "新增",
        DiffKind::Modified => "修改",
        DiffKind::AllowedChange => "允许变化",
    }
}

fn decode_key(token: &str) -> String {
    datarepro_core::canonical::CompositeKey::decode_component_values(token)
        .map(|parts| parts.join("|"))
        .unwrap_or_else(|| token.to_string())
}

fn value_label(item: &DiffItem, left: bool) -> String {
    let ordinals = if left {
        &item.left_ordinals
    } else {
        &item.right_ordinals
    };
    let raw = if left {
        item.left_value.as_deref()
    } else {
        item.right_value.as_deref()
    };
    let canonical = if left {
        item.left_canonical_value.as_deref()
    } else {
        item.right_canonical_value.as_deref()
    };
    if ordinals.is_empty() && raw.is_none() && canonical.is_none() {
        return "无记录".into();
    }
    if matches!(item.kind, DiffKind::Missing) && !left && ordinals.is_empty() {
        return "无记录".into();
    }
    if matches!(item.kind, DiffKind::Added) && left && ordinals.is_empty() {
        return "无记录".into();
    }
    classify_value(raw, canonical)
}

fn classify_value(raw: Option<&str>, canonical: Option<&str>) -> String {
    let canon = canonical.unwrap_or("");
    let text = raw.unwrap_or(canon);
    if canon.eq_ignore_ascii_case("null")
        || canon == "<null>"
        || text.eq_ignore_ascii_case("null")
        || canonical == Some("Null")
    {
        return "空值".into();
    }
    if raw == Some("") || (raw.is_none() && canonical == Some("")) {
        return "空串".into();
    }
    if is_zero(text) || is_zero(canon) {
        return "零".into();
    }
    if text.is_empty() && canonical.is_none() && raw.is_none() {
        return "无记录".into();
    }
    if !text.is_empty() {
        text.to_string()
    } else if !canon.is_empty() {
        canon.to_string()
    } else {
        "空串".into()
    }
}

fn is_zero(value: &str) -> bool {
    matches!(value, "0" | "0.0" | "0.00" | "+0" | "-0")
}

fn select_diff(bridge: &mut Bridge, params: &Value) -> Result<Value, String> {
    reject_paths(params, "差异选择不接受路径参数")?;
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Params {
        diff_id: String,
        selected: bool,
    }
    let parsed: Params = serde_json::from_value(params.clone()).map_err(|_| "无效选择参数")?;
    let run_id = current_run_id(bridge)?;
    let store = DiffStore::open(diffs_db(bridge, &run_id)?).map_err(|e| e.to_string())?;
    let exists = store
        .list_all_diff_items(&run_id)
        .map_err(|e| e.to_string())?
        .iter()
        .any(|item| item.diff_id == parsed.diff_id);
    if !exists {
        return Err("差异项不存在".into());
    }
    if parsed.selected {
        bridge.workbench.selected.insert(parsed.diff_id);
    } else {
        bridge.workbench.selected.remove(&parsed.diff_id);
    }
    Ok(json!({
        "selected_ids": bridge.workbench.selected.iter().cloned().collect::<Vec<_>>(),
        "selected_count": bridge.workbench.selected.len(),
    }))
}

fn selected_items(bridge: &Bridge) -> Result<Vec<DiffItem>, String> {
    let run_id = current_run_id(bridge)?;
    let store = DiffStore::open(diffs_db(bridge, &run_id)?).map_err(|e| e.to_string())?;
    let all = store
        .list_all_diff_items(&run_id)
        .map_err(|e| e.to_string())?;
    let mut selected = Vec::new();
    for id in &bridge.workbench.selected {
        let item = all
            .iter()
            .find(|item| item.diff_id == *id)
            .cloned()
            .ok_or_else(|| format!("差异项 `{id}` 不存在"))?;
        selected.push(item);
    }
    Ok(selected)
}

fn preview_diff_target(bridge: &mut Bridge) -> Result<Value, String> {
    let selected = selected_items(bridge)?;
    if selected.is_empty() {
        return Err("请先选择差异项".into());
    }
    let ignored = ignored_fields(bridge)?;
    let target = freeze_target(
        &selected,
        &ignored,
        datarepro_core::target::TargetBinding {
            profile_digest: "preview".into(),
            seed_digest: "preview".into(),
        },
    )
    .map_err(|e| e.to_string())?;
    let lines: Vec<String> = target
        .conditions
        .iter()
        .map(|condition| match condition.kind {
            DiffKind::Missing => format!("{} 缺失", decode_key(&condition.key_token)),
            DiffKind::Added => format!("{} 新增", decode_key(&condition.key_token)),
            DiffKind::Modified => format!(
                "{} 的 {} 由 {} 改为 {}",
                decode_key(&condition.key_token),
                condition.field.clone().unwrap_or_default(),
                condition
                    .left_canonical_value
                    .clone()
                    .unwrap_or_else(|| "无记录".into()),
                condition
                    .right_canonical_value
                    .clone()
                    .unwrap_or_else(|| "无记录".into())
            ),
            other => other.as_str().to_string(),
        })
        .collect();
    Ok(json!({
        "conditions": target.conditions,
        "preview": lines.join(" 且 "),
        "count": lines.len(),
    }))
}

fn ignored_fields(bridge: &Bridge) -> Result<Vec<String>, String> {
    let Some(rev) = bridge.session.latest_revision()? else {
        return Ok(Vec::new());
    };
    let contract: CompareContract =
        serde_json::from_str(&rev.config_json).map_err(|e| e.to_string())?;
    Ok(contract
        .ignored_fields
        .into_iter()
        .map(|item| item.field)
        .collect())
}

fn load_diff_evidence(bridge: &mut Bridge, params: &Value) -> Result<Value, String> {
    reject_paths(params, "证据查询不接受路径参数")?;
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Params {
        diff_id: String,
    }
    let parsed: Params = serde_json::from_value(params.clone()).map_err(|_| "无效证据参数")?;
    let run_id = current_run_id(bridge)?;
    let root = bridge.session.opened()?.root().to_path_buf();
    let store = DiffStore::open(diffs_db(bridge, &run_id)?).map_err(|e| e.to_string())?;
    let item = store
        .list_all_diff_items(&run_id)
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|item| item.diff_id == parsed.diff_id)
        .ok_or("差异项不存在")?;
    let manifest_path = root
        .join("runs")
        .join(&run_id)
        .join("compare_manifest.json");
    let manifest: datarepro_infra::compare_service::CompareManifest =
        serde_json::from_str(&fs::read_to_string(&manifest_path).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
    let snapshots = SnapshotStore::open(root.join("runs").join(&run_id).join("snapshots.sqlite"))
        .map_err(|e| e.to_string())?;
    let input_rows = input_index(bridge)?;
    let left = side_evidence(
        &snapshots,
        manifest
            .left_snapshot
            .as_ref()
            .map(|s| s.snapshot_id.as_str()),
        item.left_ordinals.first().copied(),
        &input_rows,
    )?;
    let right = side_evidence(
        &snapshots,
        manifest
            .right_snapshot
            .as_ref()
            .map(|s| s.snapshot_id.as_str()),
        item.right_ordinals.first().copied(),
        &input_rows,
    )?;
    Ok(json!({
        "diff_id": item.diff_id,
        "left": left,
        "right": right,
    }))
}

fn input_index(bridge: &Bridge) -> Result<Vec<datarepro_core::source_trace::InputKeyRow>, String> {
    let Some(rev) = bridge.session.latest_revision()? else {
        return Ok(Vec::new());
    };
    let contract: CompareContract =
        serde_json::from_str(&rev.config_json).map_err(|e| e.to_string())?;
    let compiled = compile_contract(&contract).map_err(|violations| {
        violations
            .first()
            .map(|item| item.message.clone())
            .unwrap_or_else(|| "规则不能编译".into())
    })?;
    let path = bridge
        .workbench
        .input_path
        .clone()
        .or_else(|| bridge.session.run.input.clone())
        .or_else(|| bridge.workbench.left_path.clone())
        .or_else(|| bridge.workbench.right_path.clone());
    let Some(path) = path else {
        return Ok(Vec::new());
    };
    index_csv_input_keys(&path, &compiled, &CsvReadOptions::default()).map_err(|e| e.to_string())
}

fn side_evidence(
    snapshots: &SnapshotStore,
    snapshot_id: Option<&str>,
    ordinal: Option<u64>,
    input_rows: &[datarepro_core::source_trace::InputKeyRow],
) -> Result<Value, String> {
    let (Some(snapshot_id), Some(ordinal)) = (snapshot_id, ordinal) else {
        return Ok(json!({
            "confidence": "unknown",
            "label": "未知",
            "reason": "该侧没有对应记录",
        }));
    };
    let Some(record) = snapshots
        .get_record(snapshot_id, ordinal)
        .map_err(|e| e.to_string())?
    else {
        return Ok(json!({
            "confidence": "unknown",
            "label": "未知",
            "reason": "快照中找不到该记录",
        }));
    };
    let trace = trace_stored_record(&record, input_rows);
    let (confidence, label) = match trace.confidence {
        SourceConfidence::Direct => ("direct", "直接证据"),
        SourceConfidence::Inferred => ("inferred", "推断"),
        SourceConfidence::Unknown => ("unknown", "未知"),
    };
    Ok(json!({
        "confidence": confidence,
        "label": label,
        "reason": trace.reason,
        "sources": trace.sources,
        "inferred_inputs": trace.inferred_inputs,
    }))
}

fn start_replay(bridge: &mut Bridge) -> Result<Value, String> {
    let selected = selected_items(bridge)?;
    if selected.is_empty() {
        return Err("请先选择可重放的差异项".into());
    }
    if selected.iter().any(|item| {
        matches!(
            item.kind,
            DiffKind::AmbiguousGroup
                | DiffKind::InvalidKeyLeft
                | DiffKind::InvalidKeyRight
                | DiffKind::AllowedChange
        )
    }) {
        return Err("歧义或不可比项不能启动重放".into());
    }
    let mode = bridge
        .session
        .opened()?
        .meta()
        .map_err(|e| e.to_string())?
        .mode;
    if mode == ProjectMode::SnapshotOnly {
        return Err("快照模式不能启动重放".into());
    }
    let run_id = current_run_id(bridge)?;
    let ids: Vec<String> = selected.iter().map(|item| item.diff_id.clone()).collect();
    freeze_run_target(bridge.session.writable()?.root(), &run_id, &ids)
        .map_err(|e| e.to_string())?;
    Ok(json!({
        "allowed": true,
        "started": false,
        "run_id": run_id,
        "reason": "目标已冻结，约简进度在后续任务展示",
    }))
}

#[cfg(test)]
pub fn run_s1_compare_for_test(bridge: &mut Bridge) -> Result<(), String> {
    let req = crate::run_center::prepare_dual_run(bridge)?;
    crate::run_center::mark_run_started(bridge);
    crate::run_center::finish_dual_run(bridge, crate::run_center::run_dual(req));
    if bridge
        .session
        .run
        .last_result
        .as_ref()
        .is_none_or(|item| item["show_diffs"] != true)
    {
        return Err("S1 比较未生成差异".into());
    }
    Ok(())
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
            let guard = crate::run_center::ADAPTER_TEST_LOCK
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let dir = std::env::temp_dir().join(format!("datarepro-diff-{}", uuid::Uuid::new_v4()));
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
            "operation": op, "protocol": 1, "request_id": "diff", "params": params
        }))
        .unwrap()
    }

    fn exec(bridge: &mut Bridge, op: &str, params: Value) -> Result<Value, String> {
        bridge
            .execute(&req(op, params), None)
            .map(|response| response.data.unwrap())
    }

    fn collect_pages(bridge: &mut Bridge) -> Vec<Value> {
        let mut pages = Vec::new();
        let mut cursor = None;
        loop {
            let mut params = json!({"page_size": 2});
            if let Some(value) = &cursor {
                params["cursor"] = json!(value);
            }
            let page = exec(bridge, "load_diff_workbench", params).unwrap();
            let next = page["next_cursor"].as_str().map(str::to_string);
            let more = page["has_more"] == true;
            pages.push(page);
            if !more {
                break;
            }
            cursor = next;
        }
        pages
    }

    #[test]
    fn workbench_rejects_paths_and_keeps_selection_across_three_pages() {
        let _iso = Isolated::new();
        let mut bridge = Bridge::new(Journal::open(std::path::Path::new(":memory:")).unwrap());
        assert!(exec(&mut bridge, "start_diff_trial", json!({"path": "C:/tmp"})).is_err());
        exec(&mut bridge, "start_diff_trial", json!({})).unwrap();
        run_s1_compare_for_test(&mut bridge).unwrap();
        let pages = collect_pages(&mut bridge);
        assert!(pages.len() >= 3, "S1 差异应跨至少 3 页: {}", pages.len());
        let mut picked = Vec::new();
        for page in &pages {
            let id = page["items"][0]["diff_id"].as_str().unwrap().to_string();
            exec(
                &mut bridge,
                "select_diff",
                json!({"diff_id": id, "selected": true}),
            )
            .unwrap();
            picked.push(id);
        }
        let first = exec(&mut bridge, "load_diff_workbench", json!({"page_size": 2})).unwrap();
        assert_eq!(first["selected_count"], picked.len());
        for id in &picked {
            assert!(first["selected_ids"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item == id));
        }
        let hidden = exec(
            &mut bridge,
            "load_diff_workbench",
            json!({"page_size": 2, "key_query": "00123"}),
        )
        .unwrap();
        assert!(hidden["hidden_count"].as_u64().unwrap() >= 1, "{hidden}");
        assert!(hidden["selected_count"].as_u64().unwrap() >= 3);
    }

    #[test]
    fn s1_preview_shows_dual_conditions_and_direct_evidence() {
        let _iso = Isolated::new();
        let mut bridge = Bridge::new(Journal::open(std::path::Path::new(":memory:")).unwrap());
        exec(&mut bridge, "start_diff_trial", json!({})).unwrap();
        run_s1_compare_for_test(&mut bridge).unwrap();
        let all = exec(&mut bridge, "load_diff_workbench", json!({"page_size": 20})).unwrap();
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
            &mut bridge,
            "select_diff",
            json!({"diff_id": missing["diff_id"], "selected": true}),
        )
        .unwrap();
        exec(
            &mut bridge,
            "select_diff",
            json!({"diff_id": amount["diff_id"], "selected": true}),
        )
        .unwrap();
        let preview = exec(&mut bridge, "preview_diff_target", json!({})).unwrap();
        let text = preview["preview"].as_str().unwrap();
        assert!(text.contains("00123 缺失"), "{text}");
        assert!(text.contains("123 的 amount"), "{text}");
        assert!(text.contains("且"), "{text}");
        let evidence = exec(
            &mut bridge,
            "load_diff_evidence",
            json!({"diff_id": missing["diff_id"]}),
        )
        .unwrap();
        assert_eq!(evidence["left"]["confidence"], "direct", "{evidence}");
        let replay = exec(&mut bridge, "start_replay", json!({})).unwrap();
        assert_eq!(replay["allowed"], true);
        assert_eq!(replay["started"], false);
    }

    #[test]
    fn snapshot_and_ambiguity_cannot_start_replay() {
        let _iso = Isolated::new();
        let mut bridge = Bridge::new(Journal::open(std::path::Path::new(":memory:")).unwrap());
        exec(&mut bridge, "start_snapshot_diff_trial", json!({})).unwrap();
        let page = exec(&mut bridge, "load_diff_workbench", json!({"page_size": 20})).unwrap();
        assert_eq!(page["snapshot_blocks_replay"], true);
        let labels: Vec<String> = page["items"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|item| {
                [
                    item["left_label"].as_str().unwrap_or("").to_string(),
                    item["right_label"].as_str().unwrap_or("").to_string(),
                ]
            })
            .collect();
        assert!(labels.iter().any(|item| item == "无记录"), "{labels:?}");
        assert!(labels.iter().any(|item| item == "空值"), "{labels:?}");
        assert!(labels.iter().any(|item| item == "空串"), "{labels:?}");
        assert!(labels.iter().any(|item| item == "零"), "{labels:?}");
        let first = page["items"][0]["diff_id"].as_str().unwrap();
        exec(
            &mut bridge,
            "select_diff",
            json!({"diff_id": first, "selected": true}),
        )
        .unwrap();
        let err = exec(&mut bridge, "start_replay", json!({})).unwrap_err();
        assert!(err.contains("快照模式不能启动重放"), "{err}");
        let evidence = exec(&mut bridge, "load_diff_evidence", json!({"diff_id": first})).unwrap();
        let left = evidence["left"]["confidence"].as_str().unwrap_or("");
        let right = evidence["right"]["confidence"].as_str().unwrap_or("");
        assert!(
            left == "inferred" || right == "inferred" || left == "unknown" || right == "unknown",
            "{evidence}"
        );

        exec(&mut bridge, "start_ambiguous_diff_trial", json!({})).unwrap();
        let ambig = exec(
            &mut bridge,
            "load_diff_workbench",
            json!({"page_size": 20, "kinds": ["ambiguous_group"]}),
        )
        .unwrap();
        assert!(ambig["total_matched"].as_u64().unwrap() >= 1, "{ambig}");
        let id = ambig["items"][0]["diff_id"].as_str().unwrap();
        exec(
            &mut bridge,
            "select_diff",
            json!({"diff_id": id, "selected": true}),
        )
        .unwrap();
        let err = exec(&mut bridge, "start_replay", json!({})).unwrap_err();
        assert!(
            err.contains("快照模式不能启动重放") || err.contains("歧义"),
            "{err}"
        );
    }
}
