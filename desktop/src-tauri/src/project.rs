use datarepro_core::project::{
    ClonedRunDraft, InputRecord, ProjectMeta, ProjectMode, RetentionPolicy,
};
use datarepro_infra::history_store::{
    preview_cleanup, query_run_history, CleanupAction, CleanupPreview, HistoryQueryFilter,
    RunHistoryEntry,
};
use datarepro_infra::project_store::ProjectStore;
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
};

const S0_LEFT: &str = include_str!("../../../tests/fixtures/synthetic/s0/s0_left.csv");
const S0_RIGHT: &str = include_str!("../../../tests/fixtures/synthetic/s0/s0_right_reordered.csv");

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
pub struct Session {
    store: Option<ProjectStore>,
    readonly: bool,
    trial: bool,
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
        Ok(meta)
    }

    pub fn open(&mut self, root: &Path, readonly: bool) -> Result<ProjectMeta, String> {
        let (store, meta) = ProjectStore::open(root).map_err(|e| e.to_string())?;
        self.store = Some(store);
        self.readonly = readonly;
        self.trial = false;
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

    fn opened(&self) -> Result<&ProjectStore, String> {
        self.store.as_ref().ok_or_else(|| "尚未打开项目".into())
    }

    fn writable(&self) -> Result<&ProjectStore, String> {
        if self.readonly {
            return Err("只读模式禁止写入".into());
        }
        self.opened()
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
        .save_profile_draft(None, "试用规则", None, None, "{}", "试用示例")
        .map_err(|e| e.to_string())?;
    let rev = store
        .freeze_profile_revision(&draft.draft_id, None)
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
}
