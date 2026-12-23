use datarepro_core::project::{
    ClonedRunDraft, InputRecord, ProfileDraft, ProfileRevision, ProjectMeta, ProjectMode,
    RetentionPolicy,
};
use datarepro_core::rules::{compile_contract, CompareContract};
use datarepro_infra::history_store::{
    preview_cleanup, query_run_history, CleanupAction, CleanupPreview, HistoryQueryFilter,
    RunHistoryEntry,
};
use datarepro_infra::inspect_service::{run_inspect, InspectRequest};
use datarepro_infra::project_store::{ProjectStore, PROJECT_DB_FILENAME};
use rusqlite::Connection;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
};

pub(crate) const S0_LEFT: &str = include_str!("../../../tests/fixtures/synthetic/s0/s0_left.csv");
const S0_RIGHT: &str = include_str!("../../../tests/fixtures/synthetic/s0/s0_right_reordered.csv");
pub const S0_CONTRACT: &str = r#"{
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
    {"canonical_name":"updated_at","field_type":"date_time","date_format":"%Y-%m-%dT%H:%M:%SZ"}
  ],
  "business_keys": ["sku"],
  "ignored_fields": [],
  "allowed_changes": []
}"#;

#[derive(Default)]
pub struct Dirs(HashMap<String, PathBuf>);

impl Dirs {
    pub fn register(&mut self, path: PathBuf) -> Result<String, String> {
        let dir = path.canonicalize().map_err(|_| "无法访问所选目录")?;
        if !dir.is_dir() {
            return Err("请选择项目目录".into());
        }
        let id = uuid::Uuid::new_v4().to_string();
        self.0.insert(id.clone(), dir);
        Ok(id)
    }

    pub fn resolve(&self, id: &str) -> Result<PathBuf, String> {
        let path = self.0.get(id).ok_or("未选择此目录")?;
        if path.canonicalize().ok().as_ref() != Some(path) {
            return Err("所选目录已变更，请重新选择".into());
        }
        Ok(path.clone())
    }
}

#[derive(Default)]
pub struct RunBinding {
    pub left: Option<datarepro_infra::adapter_registry::AdapterRef>,
    pub right: Option<datarepro_infra::adapter_registry::AdapterRef>,
    pub input: Option<PathBuf>,
    pub seed: Option<PathBuf>,
    pub last_run: Option<String>,
    pub started: Option<std::time::Instant>,
    pub duration_ms: Option<u64>,
    pub last_result: Option<Value>,
    pub close_pending: bool,
    pub recycle: String,
}

#[derive(Default)]
pub struct Session {
    store: Option<ProjectStore>,
    readonly: bool,
    trial: bool,
    pub run: RunBinding,
}

impl Session {
    pub fn start_trial(&mut self, trial_root: &Path) -> Result<ProjectMeta, String> {
        fs::create_dir_all(trial_root).map_err(|e| e.to_string())?;
        let root = trial_root.join(format!("trial-{}", uuid::Uuid::new_v4().simple()));
        let (mut store, meta) = ProjectStore::create(
            &root,
            "试用示例",
            ProjectMode::SnapshotOnly,
            RetentionPolicy::WorkSession,
        )
        .map_err(|e| e.to_string())?;
        let input_ids = write_trial_inputs(&store)?;
        seed_trial_run(&mut store, &input_ids)?;
        self.store = Some(store);
        self.readonly = false;
        self.trial = true;
        self.run = RunBinding::default();
        Ok(meta)
    }

    pub fn create(
        &mut self,
        root: &Path,
        name: &str,
        mode: ProjectMode,
    ) -> Result<ProjectMeta, String> {
        let (store, meta) = ProjectStore::create(root, name, mode, RetentionPolicy::WorkSession)
            .map_err(|e| e.to_string())?;
        self.store = Some(store);
        self.readonly = false;
        self.trial = false;
        self.run = RunBinding::default();
        Ok(meta)
    }

    pub fn open(&mut self, root: &Path, readonly: bool) -> Result<ProjectMeta, String> {
        let (store, meta) = ProjectStore::open(root).map_err(|e| e.to_string())?;
        self.store = Some(store);
        self.readonly = readonly;
        self.trial = false;
        self.run = RunBinding::default();
        Ok(meta)
    }

    pub fn snapshot(&self) -> Result<Option<serde_json::Value>, String> {
        let Some(store) = &self.store else {
            return Ok(None);
        };
        let meta = store.meta().map_err(|e| e.to_string())?;
        Ok(Some(serde_json::json!({
            "project_id": meta.project_id,
            "name": meta.name,
            "mode": meta.mode,
            "readonly": self.readonly,
            "trial": self.trial,
        })))
    }

    pub fn archive_run(&self, run_id: &str) -> Result<(), String> {
        self.writable()?
            .archive_run(run_id)
            .map_err(|e| e.to_string())
    }

    pub fn history(&self, filter: &HistoryQueryFilter) -> Result<Vec<RunHistoryEntry>, String> {
        query_run_history(self.opened()?, filter).map_err(|e| e.to_string())
    }

    pub fn clone_run(&self, run_id: &str, reason: &str) -> Result<ClonedRunDraft, String> {
        self.writable()?
            .clone_run_to_draft(run_id, reason)
            .map_err(|e| e.to_string())
    }

    pub fn rebind_input(&self, input_id: &str, source: &Path) -> Result<InputRecord, String> {
        self.writable()?
            .reverify_expired_input(input_id, source)
            .map_err(|e| e.to_string())
    }

    pub fn preview_cleanup(&self, action: &CleanupAction) -> Result<CleanupPreview, String> {
        preview_cleanup(self.opened()?, action).map_err(|e| e.to_string())
    }

    pub fn trial_input_path(&self, side: &str) -> Result<PathBuf, String> {
        if !self.trial {
            return Err("只有试用示例可直接登记内置输入".into());
        }
        let name = match side {
            "left" => "s0_left.csv",
            "right" => "s0_right_reordered.csv",
            _ => return Err("未知试用输入".into()),
        };
        Ok(self.opened()?.root().join("work").join(name))
    }

    pub fn load_rule_editor(&mut self) -> Result<Value, String> {
        let (drafts, revisions) = self.list_rules()?;
        let latest_revision = revisions.last().cloned();
        let draft = if let Some(existing) = drafts.last() {
            existing.clone()
        } else if self.readonly {
            ProfileDraft {
                draft_id: String::new(),
                project_id: latest_revision
                    .as_ref()
                    .map(|rev| rev.project_id.clone())
                    .unwrap_or_default(),
                name: latest_revision
                    .as_ref()
                    .map(|rev| rev.name.clone())
                    .unwrap_or_else(|| "规则草稿".into()),
                base_profile_id: latest_revision.as_ref().map(|rev| rev.profile_id.clone()),
                base_revision: latest_revision.as_ref().map(|rev| rev.revision),
                config_json: latest_revision
                    .as_ref()
                    .map(|rev| rev.config_json.clone())
                    .filter(|json| parse_contract(json).is_ok())
                    .unwrap_or_else(|| S0_CONTRACT.to_string()),
                edit_reason: "只读回看".into(),
                updated_at: String::new(),
            }
        } else {
            let config = latest_revision
                .as_ref()
                .map(|rev| rev.config_json.clone())
                .filter(|json| parse_contract(json).is_ok())
                .unwrap_or_else(|| S0_CONTRACT.to_string());
            let (base_id, base_rev) = latest_revision
                .as_ref()
                .map(|rev| (Some(rev.profile_id.clone()), Some(rev.revision)))
                .unwrap_or((None, None));
            self.writable()?
                .save_profile_draft(
                    None,
                    latest_revision
                        .as_ref()
                        .map(|rev| rev.name.as_str())
                        .unwrap_or("规则草稿"),
                    base_id.as_deref(),
                    base_rev,
                    &config,
                    "打开规则编辑",
                )
                .map_err(|e| e.to_string())?
        };
        let compiled = compile_config(&draft.config_json);
        Ok(json!({
            "draft": draft,
            "revisions": revisions,
            "latest_revision": latest_revision,
            "default_contract": serde_json::from_str::<Value>(S0_CONTRACT).unwrap(),
            "compile": compiled,
        }))
    }

    pub fn save_rule_draft(
        &self,
        draft_id: Option<&str>,
        name: &str,
        config_json: &str,
        edit_reason: &str,
        base_profile_id: Option<&str>,
        base_revision: Option<u32>,
    ) -> Result<ProfileDraft, String> {
        let _: Value = serde_json::from_str(config_json).map_err(|_| "规则草稿必须是合法 JSON")?;
        self.writable()?
            .save_profile_draft(
                draft_id,
                name,
                base_profile_id,
                base_revision,
                config_json,
                edit_reason,
            )
            .map_err(|e| e.to_string())
    }

    pub fn compile_rule_draft(&self, config_json: &str) -> Result<Value, String> {
        self.opened()?;
        Ok(compile_config(config_json))
    }

    pub fn preview_rule_impact(
        &self,
        input_path: &Path,
        config_json: &str,
        full_scan: bool,
    ) -> Result<Value, String> {
        let store = self.opened()?;
        let compiled = compile_config(config_json);
        if compiled["can_run"] != true {
            return Ok(json!({
                "can_run": false,
                "compile": compiled,
            }));
        }
        let work = store.root().join("work");
        fs::create_dir_all(&work).map_err(|e| e.to_string())?;
        let contract_path = work.join("desktop-rule-preview.json");
        fs::write(&contract_path, config_json).map_err(|e| e.to_string())?;
        let report = run_inspect(&InspectRequest {
            input_path: input_path.to_path_buf(),
            project_dir: Some(store.root().to_path_buf()),
            contract_path: Some(contract_path),
            full_scan,
            key_columns: Vec::new(),
            save_revision: false,
            profile_id: None,
            profile_name: String::new(),
            edit_reason: String::new(),
            csv_options: Default::default(),
        })
        .map_err(|fail| fail.summary)?;
        let impact = report
            .rule_impact_preview
            .ok_or_else(|| "引擎未返回规则影响预演".to_string())?;
        Ok(json!({
            "can_run": true,
            "compile": compiled,
            "key_merge_risk_groups": impact.key_merge_risk_groups,
            "key_merge_risk_rows": impact.key_merge_risk_rows,
            "conversion_error_rows": impact.conversion_error_rows,
            "ignored_fields": impact.ignored_fields,
            "scope_rows_evaluated": impact.scope_rows_evaluated,
            "compiled_digest": impact.compiled_digest,
        }))
    }

    pub fn freeze_rule_revision(&mut self, draft_id: &str) -> Result<ProfileRevision, String> {
        let draft = self
            .opened()?
            .get_profile_draft(draft_id)
            .map_err(|e| e.to_string())?;
        let compiled = compile_config(&draft.config_json);
        if compiled["can_run"] != true {
            let first = compiled["violations"]
                .as_array()
                .and_then(|items| items.first())
                .and_then(|item| item["code"].as_str())
                .unwrap_or("RULE_CONFLICT");
            return Err(format!("冲突规则不能运行：{first}"));
        }
        let target = if let Some(id) = draft.base_profile_id.clone() {
            Some(id)
        } else {
            self.list_rules()?
                .1
                .last()
                .map(|rev| rev.profile_id.clone())
        };
        self.writable_mut()?
            .freeze_profile_revision(draft_id, target.as_deref())
            .map_err(|e| e.to_string())
    }

    pub fn get_rule_revision(
        &self,
        profile_id: &str,
        revision: u32,
    ) -> Result<ProfileRevision, String> {
        self.opened()?
            .get_profile_revision(profile_id, revision)
            .map_err(|e| e.to_string())
    }

    pub(crate) fn latest_revision(&self) -> Result<Option<ProfileRevision>, String> {
        Ok(self.list_rules()?.1.last().cloned())
    }

    fn list_rules(&self) -> Result<(Vec<ProfileDraft>, Vec<ProfileRevision>), String> {
        let store = self.opened()?;
        let db =
            Connection::open(store.root().join(PROJECT_DB_FILENAME)).map_err(|e| e.to_string())?;
        let mut drafts = Vec::new();
        {
            let mut stmt = db
                .prepare(
                    "SELECT draft_id, project_id, name, base_profile_id, base_revision, config_json, edit_reason, updated_at
                     FROM profile_drafts ORDER BY updated_at ASC",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |r| {
                    Ok(ProfileDraft {
                        draft_id: r.get(0)?,
                        project_id: r.get(1)?,
                        name: r.get(2)?,
                        base_profile_id: r.get(3)?,
                        base_revision: r.get(4)?,
                        config_json: r.get(5)?,
                        edit_reason: r.get(6)?,
                        updated_at: r.get(7)?,
                    })
                })
                .map_err(|e| e.to_string())?;
            for row in rows {
                drafts.push(row.map_err(|e| e.to_string())?);
            }
        }
        let mut revisions = Vec::new();
        {
            let mut stmt = db
                .prepare(
                    "SELECT profile_id, revision, project_id, name, config_json, digest, edit_reason, created_at
                     FROM profile_revisions ORDER BY created_at ASC, revision ASC",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |r| {
                    Ok(ProfileRevision {
                        profile_id: r.get(0)?,
                        revision: r.get(1)?,
                        project_id: r.get(2)?,
                        name: r.get(3)?,
                        config_json: r.get(4)?,
                        digest: r.get(5)?,
                        edit_reason: r.get(6)?,
                        created_at: r.get(7)?,
                    })
                })
                .map_err(|e| e.to_string())?;
            for row in rows {
                revisions.push(row.map_err(|e| e.to_string())?);
            }
        }
        Ok((drafts, revisions))
    }

    pub(crate) fn opened(&self) -> Result<&ProjectStore, String> {
        self.store.as_ref().ok_or_else(|| "尚未打开项目".into())
    }

    pub(crate) fn writable(&self) -> Result<&ProjectStore, String> {
        if self.readonly {
            return Err("只读模式禁止写入".into());
        }
        self.opened()
    }

    pub(crate) fn writable_mut(&mut self) -> Result<&mut ProjectStore, String> {
        if self.readonly {
            return Err("只读模式禁止写入".into());
        }
        self.store.as_mut().ok_or_else(|| "尚未打开项目".into())
    }

    pub(crate) fn is_readonly(&self) -> bool {
        self.readonly
    }

    pub(crate) fn is_trial(&self) -> bool {
        self.trial
    }

    pub(crate) fn mark_trial(&mut self) {
        self.trial = true;
    }

    #[cfg(test)]
    pub fn store(&self) -> &ProjectStore {
        self.store.as_ref().unwrap()
    }

    #[cfg(test)]
    pub fn store_mut(&mut self) -> &mut ProjectStore {
        self.store.as_mut().unwrap()
    }
}

fn parse_contract(config_json: &str) -> Result<CompareContract, String> {
    serde_json::from_str(config_json).map_err(|e| format!("比较契约 JSON 语法错误: {e}"))
}

fn compile_config(config_json: &str) -> Value {
    match parse_contract(config_json) {
        Err(message) => json!({
            "can_run": false,
            "violations": [{"field_path": "contract", "code": "INVALID_CONTRACT_JSON", "message": message}],
        }),
        Ok(contract) => match compile_contract(&contract) {
            Ok(compiled) => json!({
                "can_run": true,
                "violations": [],
                "canonical_json": compiled.canonical_json,
            }),
            Err(violations) => json!({
                "can_run": false,
                "violations": violations,
            }),
        },
    }
}

fn write_trial_inputs(store: &ProjectStore) -> Result<Vec<String>, String> {
    let dir = store.root().join("work");
    let left = dir.join("s0_left.csv");
    let right = dir.join("s0_right_reordered.csv");
    fs::write(&left, S0_LEFT).map_err(|e| e.to_string())?;
    fs::write(&right, S0_RIGHT).map_err(|e| e.to_string())?;
    let left_id = store
        .register_input_file(&left, "text/csv", None, Some("utf-8"))
        .map_err(|e| e.to_string())?
        .input_id;
    let right_id = store
        .register_input_file(&right, "text/csv", None, Some("utf-8"))
        .map_err(|e| e.to_string())?
        .input_id;
    Ok(vec![left_id, right_id])
}

fn seed_trial_run(store: &mut ProjectStore, input_ids: &[String]) -> Result<(), String> {
    let draft = store
        .save_profile_draft(None, "试用规则", None, None, S0_CONTRACT, "试用示例")
        .map_err(|e| e.to_string())?;
    let rev = store
        .freeze_profile_revision(&draft.draft_id, None)
        .map_err(|e| e.to_string())?;
    store
        .save_profile_draft(
            Some(&draft.draft_id),
            "试用规则",
            Some(&rev.profile_id),
            Some(rev.revision),
            S0_CONTRACT,
            "试用示例",
        )
        .map_err(|e| e.to_string())?;
    store
        .create_frozen_run(
            None,
            ProjectMode::SnapshotOnly,
            &rev.profile_id,
            rev.revision,
            input_ids,
            None,
            "左",
            "右",
        )
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trial_creates_independent_sample_without_user_files() {
        let root = std::env::temp_dir().join(format!("datarepro-trial-{}", uuid::Uuid::new_v4()));
        let mut session = Session::default();
        let meta = session.start_trial(&root).unwrap();
        assert_eq!(meta.name, "试用示例");
        assert_eq!(meta.mode, ProjectMode::SnapshotOnly);
        let snap = session.snapshot().unwrap().unwrap();
        assert_eq!(snap["trial"], true);
        assert_eq!(snap["readonly"], false);
        let inputs = root
            .read_dir()
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path()
            .join("inputs");
        assert_eq!(inputs.read_dir().unwrap().count(), 2);
        let history = session.history(&HistoryQueryFilter::default()).unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].baseline_label, "左");
        assert_eq!(history[0].candidate_label, "右");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn readonly_open_rejects_archive_and_same_name_projects_stay_apart() {
        let base = std::env::temp_dir().join(format!("datarepro-prj-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&base).unwrap();
        let left = base.join("left");
        let right = base.join("right");
        let mut session = Session::default();
        let a = session
            .create(&left, "同名项目", ProjectMode::SnapshotOnly)
            .unwrap();
        let b = session
            .create(&right, "同名项目", ProjectMode::DualImport)
            .unwrap();
        assert_ne!(a.project_id, b.project_id);
        session.open(&left, true).unwrap();
        assert_eq!(session.snapshot().unwrap().unwrap()["readonly"], true);
        assert!(session
            .archive_run("run_missing")
            .unwrap_err()
            .contains("只读"));
        session.open(&left, false).unwrap();
        assert!(session.archive_run("run_missing").is_err());
        let _ = fs::remove_dir_all(base);
    }

    #[test]
    fn clone_keeps_history_and_expired_input_can_be_rebound() {
        let root = std::env::temp_dir().join(format!("datarepro-hist-{}", uuid::Uuid::new_v4()));
        let src = root.join("src.csv");
        fs::create_dir_all(&root).unwrap();
        fs::write(&src, S0_LEFT).unwrap();
        let mut session = Session::default();
        session
            .create(&root.join("proj"), "历史项目", ProjectMode::SnapshotOnly)
            .unwrap();
        let input = session
            .store()
            .register_input_file(&src, "text/csv", None, Some("utf-8"))
            .unwrap();
        let draft = session
            .store()
            .save_profile_draft(None, "规则", None, None, "{}", "初始")
            .unwrap();
        let rev = session
            .store_mut()
            .freeze_profile_revision(&draft.draft_id, None)
            .unwrap();
        let run = session
            .store()
            .create_frozen_run(
                None,
                ProjectMode::SnapshotOnly,
                &rev.profile_id,
                rev.revision,
                std::slice::from_ref(&input.input_id),
                None,
                "左",
                "右",
            )
            .unwrap();
        let before = session.history(&HistoryQueryFilter::default()).unwrap();
        assert_eq!(before.len(), 1);
        let cloned = session.clone_run(&run.run_id, "复制").unwrap();
        assert_eq!(cloned.source_run_id, run.run_id);
        let after = session.history(&HistoryQueryFilter::default()).unwrap();
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].run_id, run.run_id);
        session.store().expire_input(&input.input_id).unwrap();
        let expired = session.clone_run(&run.run_id, "过期复制").unwrap();
        assert_eq!(expired.expired_input_ids, vec![input.input_id.clone()]);
        let rebound = session.rebind_input(&input.input_id, &src).unwrap();
        assert!(rebound.available);
        session.archive_run(&run.run_id).unwrap();
        assert!(session
            .history(&HistoryQueryFilter::default())
            .unwrap()
            .is_empty());
        let preview = session
            .preview_cleanup(&CleanupAction::ArchiveRun {
                run_id: run.run_id.clone(),
            })
            .unwrap();
        assert!(!preview.deletes_files);
        session.open(&root.join("proj"), true).unwrap();
        assert!(session
            .clone_run(&run.run_id, "只读")
            .unwrap_err()
            .contains("只读"));
        let _ = fs::remove_dir_all(root);
    }

    fn conflict_contract() -> String {
        S0_CONTRACT.replace(
            "\"ignored_fields\": []",
            "\"ignored_fields\": [{\"field\":\"sku\",\"reason\":\"非法忽略主键\"}]",
        )
    }

    #[test]
    fn conflict_rules_cannot_run_and_corrected_draft_saves_new_revision() {
        let root = std::env::temp_dir().join(format!("datarepro-rules-{}", uuid::Uuid::new_v4()));
        let mut session = Session::default();
        session.start_trial(&root).unwrap();
        let editor = session.load_rule_editor().unwrap();
        let draft_id = editor["draft"]["draft_id"].as_str().unwrap().to_string();
        let profile_id = editor["latest_revision"]["profile_id"]
            .as_str()
            .unwrap()
            .to_string();
        assert_eq!(editor["latest_revision"]["revision"], 1);
        assert_eq!(editor["compile"]["can_run"], true);

        session
            .save_rule_draft(
                Some(&draft_id),
                "试用规则",
                &conflict_contract(),
                "故意忽略业务键",
                Some(&profile_id),
                Some(1),
            )
            .unwrap();
        let blocked = session.compile_rule_draft(&conflict_contract()).unwrap();
        assert_eq!(blocked["can_run"], false);
        assert!(blocked["violations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["code"] == "IGNORE_BUSINESS_KEY_FORBIDDEN"));
        let left = session.trial_input_path("left").unwrap();
        let preview = session
            .preview_rule_impact(&left, &conflict_contract(), true)
            .unwrap();
        assert_eq!(preview["can_run"], false);
        assert!(session
            .freeze_rule_revision(&draft_id)
            .unwrap_err()
            .contains("IGNORE_BUSINESS_KEY_FORBIDDEN"));
        assert!(session.get_rule_revision(&profile_id, 2).is_err());

        session
            .save_rule_draft(
                Some(&draft_id),
                "试用规则",
                S0_CONTRACT,
                "纠正忽略项",
                Some(&profile_id),
                Some(1),
            )
            .unwrap();
        let frozen = session.freeze_rule_revision(&draft_id).unwrap();
        assert_eq!(frozen.revision, 2);
        let old = session.get_rule_revision(&profile_id, 1).unwrap();
        assert_eq!(old.revision, 1);
        assert!(old.config_json.contains("\"sku\""));
        let current = session.get_rule_revision(&profile_id, 2).unwrap();
        assert_eq!(current.edit_reason, "纠正忽略项");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn key_merge_preview_matches_engine_counts() {
        let root = std::env::temp_dir().join(format!("datarepro-merge-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        let csv = root.join("dup.csv");
        fs::write(
            &csv,
            "sku,product_name,qty,unit_price,amount,updated_at\nSKU-0001,A,1,1.00,1.00,2026-12-01T08:00:00Z\nSKU-0001,B,2,1.00,2.00,2026-12-01T08:01:00Z\nSKU-0002,C,3,1.00,3.00,2026-12-01T08:02:00Z\n",
        )
        .unwrap();
        let mut session = Session::default();
        session
            .create(&root.join("proj"), "合并项目", ProjectMode::SnapshotOnly)
            .unwrap();
        let preview = session
            .preview_rule_impact(&csv, S0_CONTRACT, true)
            .unwrap();
        let engine = run_inspect(&InspectRequest {
            input_path: csv.clone(),
            project_dir: Some(session.store().root().to_path_buf()),
            contract_path: Some({
                let path = root.join("engine-contract.json");
                fs::write(&path, S0_CONTRACT).unwrap();
                path
            }),
            full_scan: true,
            key_columns: Vec::new(),
            save_revision: false,
            profile_id: None,
            profile_name: String::new(),
            edit_reason: String::new(),
            csv_options: Default::default(),
        })
        .unwrap()
        .rule_impact_preview
        .unwrap();
        assert_eq!(
            preview["key_merge_risk_groups"],
            engine.key_merge_risk_groups
        );
        assert_eq!(preview["key_merge_risk_rows"], engine.key_merge_risk_rows);
        assert_eq!(engine.key_merge_risk_groups, 1);
        assert_eq!(engine.key_merge_risk_rows, 2);
        session.open(&root.join("proj"), true).unwrap();
        assert!(session
            .save_rule_draft(None, "规则", S0_CONTRACT, "只读", None, None)
            .unwrap_err()
            .contains("只读"));
        let _ = fs::remove_dir_all(root);
    }
}
