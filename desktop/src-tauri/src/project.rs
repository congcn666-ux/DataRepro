use datarepro_core::project::{ProjectMeta, ProjectMode, RetentionPolicy};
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
        let (store, meta) = ProjectStore::create(
            &root,
            "试用示例",
            ProjectMode::SnapshotOnly,
            RetentionPolicy::WorkSession,
        )
        .map_err(|e| e.to_string())?;
        write_trial_inputs(&store)?;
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

    fn writable(&self) -> Result<&ProjectStore, String> {
        if self.readonly {
            return Err("只读模式禁止写入".into());
        }
        self.store.as_ref().ok_or_else(|| "尚未打开项目".into())
    }
}

fn write_trial_inputs(store: &ProjectStore) -> Result<(), String> {
    let dir = store.root().join("work");
    let left = dir.join("s0_left.csv");
    let right = dir.join("s0_right_reordered.csv");
    fs::write(&left, S0_LEFT).map_err(|e| e.to_string())?;
    fs::write(&right, S0_RIGHT).map_err(|e| e.to_string())?;
    store
        .register_input_file(&left, "text/csv", None, Some("utf-8"))
        .map_err(|e| e.to_string())?;
    store
        .register_input_file(&right, "text/csv", None, Some("utf-8"))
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
}
