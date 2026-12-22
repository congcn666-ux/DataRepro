//! 受信入口保存在用户本机，项目只能携带冻结引用。
use crate::hash::{sha256_file_prefixed, sha256_prefixed};
use datarepro_core::ADAPTER_PROTOCOL_VERSION;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum RegistryError {
    #[error("登记参数无效：{0}")]
    Invalid(&'static str),
    #[error("本机没有该别名和修订的登记")]
    Unknown,
    #[error("入口、依赖或登记指纹发生变化，需重新登记并明确选择修订")]
    Changed,
    #[error("无法读取入口或依赖，请检查文件是否存在且可读")]
    Unavailable,
    #[error("无法访问本机登记目录：{0}")]
    Io(#[from] std::io::Error),
    #[error("本机登记库错误：{0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("登记记录格式无效")]
    Json(#[from] serde_json::Error),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AdapterFormat {
    Csv,
    Xlsx,
}

/// 只接受变量名。进程工作区和种子内容由每次调用单独准备。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdapterSpec {
    pub alias: String,
    pub protocol: u32,
    pub build_id: String,
    pub formats: BTreeSet<AdapterFormat>,
    pub allowed_env: BTreeSet<String>,
    pub supports_reset: bool,
    pub supports_trace: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdapterRef {
    pub alias: String,
    pub revision: u32,
    pub fingerprint: String,
}

/// 对外只给出声明及摘要，绝对路径仅用于本机解析。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Registration {
    pub reference: AdapterRef,
    pub spec: AdapterSpec,
    pub executable_digest: String,
    pub dependencies_digest: String,
}

#[derive(Debug)]
pub struct VerifiedAdapter {
    pub registration: Registration,
    pub executable: PathBuf,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LocalEntry {
    spec: AdapterSpec,
    executable: PathBuf,
    dependencies: BTreeSet<PathBuf>,
}

fn validate_alias(alias: &str) -> Result<(), RegistryError> {
    if alias.is_empty()
        || alias.len() > 128
        || alias == "."
        || alias == ".."
        || !alias
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))
    {
        return Err(RegistryError::Invalid(
            "别名只允许字母、数字、点、下划线和短横线",
        ));
    }
    Ok(())
}

fn file_digest(path: &Path) -> Result<String, RegistryError> {
    if !path.is_absolute() || !path.is_file() {
        return Err(RegistryError::Unavailable);
    }
    sha256_file_prefixed(path).map_err(|_| RegistryError::Unavailable)
}

impl LocalEntry {
    fn snapshot(&self, revision: u32) -> Result<Registration, RegistryError> {
        let spec = &self.spec;
        validate_alias(&spec.alias)?;
        if spec.protocol != ADAPTER_PROTOCOL_VERSION || spec.formats.is_empty() {
            return Err(RegistryError::Invalid("协议不兼容或未选择支持格式"));
        }
        if spec.build_id.trim().is_empty() || spec.build_id.chars().any(char::is_control) {
            return Err(RegistryError::Invalid("构建标识无效"));
        }
        for name in &spec.allowed_env {
            if name.is_empty()
                || name.as_bytes()[0].is_ascii_digit()
                || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            {
                return Err(RegistryError::Invalid("只允许环境变量名，不能包含赋值"));
            }
        }
        let executable_digest = file_digest(&self.executable)?;
        let dependencies = self
            .dependencies
            .iter()
            .map(|p| Ok((p, file_digest(p)?)))
            .collect::<Result<Vec<_>, RegistryError>>()?;
        let dependencies_digest = sha256_prefixed(&serde_json::to_vec(&dependencies)?);
        let fingerprint = sha256_prefixed(&serde_json::to_vec(&(
            self,
            &executable_digest,
            &dependencies_digest,
        ))?);
        Ok(Registration {
            reference: AdapterRef {
                alias: spec.alias.clone(),
                revision,
                fingerprint,
            },
            spec: spec.clone(),
            executable_digest,
            dependencies_digest,
        })
    }
}

pub struct AdapterRegistry(Connection);

impl AdapterRegistry {
    /// 不接受项目传入的注册库位置，也不回退到当前目录。
    fn user_dir() -> Result<PathBuf, RegistryError> {
        #[cfg(windows)]
        let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
        #[cfg(not(windows))]
        let base = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share"))
            });
        let base = base
            .filter(|p| p.is_absolute())
            .ok_or(RegistryError::Invalid("未找到用户应用数据目录"))?;
        Ok(base.join("DataRepro"))
    }

    pub fn open_user() -> Result<Self, RegistryError> {
        Self::open(&Self::user_dir()?)
    }

    /// 检查外来项目时绝不创建目录、数据库或表。
    pub fn resolve_user(reference: &AdapterRef) -> Result<VerifiedAdapter, RegistryError> {
        let path = Self::user_dir()?.join("trusted-adapters.sqlite");
        if !path.try_exists()? {
            return Err(RegistryError::Unknown);
        }
        let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        Self(db).resolve(reference)
    }

    fn open(dir: &Path) -> Result<Self, RegistryError> {
        fs::create_dir_all(dir)?;
        let db = Connection::open(dir.join("trusted-adapters.sqlite"))?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS trusted_adapters(
            alias TEXT NOT NULL, revision INTEGER NOT NULL, fingerprint TEXT NOT NULL,
            local_entry TEXT NOT NULL, PRIMARY KEY(alias,revision)
        )",
        )?;
        Ok(Self(db))
    }

    /// 只在用户主动登记时调用。相同的最新登记可重复提交，变化则追加修订。
    pub fn register(
        &mut self,
        spec: AdapterSpec,
        executable: &Path,
        dependencies: &[PathBuf],
    ) -> Result<Registration, RegistryError> {
        let entry = LocalEntry {
            spec,
            executable: executable.canonicalize()?,
            dependencies: dependencies
                .iter()
                .map(|p| p.canonicalize())
                .collect::<Result<_, _>>()?,
        };
        let mut info = entry.snapshot(1)?;
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let last=tx.query_row("SELECT revision,fingerprint FROM trusted_adapters WHERE alias=?1 ORDER BY revision DESC LIMIT 1",
            [&entry.spec.alias],|row|Ok((row.get::<_,u32>(0)?,row.get::<_,String>(1)?))).optional()?;
        if let Some((revision, fingerprint)) = last {
            if fingerprint == info.reference.fingerprint {
                info.reference.revision = revision;
                return Ok(info);
            }
            info.reference.revision = revision
                .checked_add(1)
                .ok_or(RegistryError::Invalid("修订号已满"))?;
        }
        tx.execute("INSERT INTO trusted_adapters(alias,revision,fingerprint,local_entry) VALUES (?1,?2,?3,?4)",
            params![entry.spec.alias,info.reference.revision,info.reference.fingerprint,serde_json::to_string(&entry)?])?;
        tx.commit()?;
        Ok(info)
    }

    /// 不按名称自动升级。每次准备调用时重新计算所有登记文件的摘要。
    pub fn resolve(&self, reference: &AdapterRef) -> Result<VerifiedAdapter, RegistryError> {
        validate_alias(&reference.alias)?;
        let (stored,raw)=self.0.query_row("SELECT fingerprint,local_entry FROM trusted_adapters WHERE alias=?1 AND revision=?2",
            params![reference.alias,reference.revision],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?)))
            .optional()?.ok_or(RegistryError::Unknown)?;
        if reference.fingerprint != stored {
            return Err(RegistryError::Changed);
        }
        let entry: LocalEntry = serde_json::from_str(&raw)?;
        let registration = entry.snapshot(reference.revision)?;
        if registration.reference != *reference {
            return Err(RegistryError::Changed);
        }
        Ok(VerifiedAdapter {
            registration,
            executable: entry.executable,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> AdapterSpec {
        AdapterSpec {
            alias: "商品-A".into(),
            protocol: 1,
            build_id: "v1".into(),
            formats: [AdapterFormat::Csv, AdapterFormat::Xlsx].into(),
            allowed_env: ["TEST_REGION".into()].into(),
            supports_reset: true,
            supports_trace: false,
        }
    }

    #[test]
    fn f05_t02_reopen_and_rehash_each_build_and_dependency() {
        let root = std::env::temp_dir().join(format!("adapter-{}", uuid::Uuid::new_v4()));
        let mut registry = AdapterRegistry::open(&root).unwrap();
        let exe = root.join("same name.exe");
        let deps = [root.join("library.dat")];
        fs::write(&exe, b"abc").unwrap();
        fs::write(&deps[0], b"111").unwrap();
        let first = registry.register(sample(), &exe, &deps).unwrap();
        assert_eq!(
            first.executable_digest,
            "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(first.reference.revision, 1);
        assert_eq!(registry.register(sample(), &exe, &deps).unwrap(), first);
        drop(registry);
        let mut registry = AdapterRegistry::open(&root).unwrap();
        let resolved = registry.resolve(&first.reference).unwrap();
        assert_eq!(resolved.registration, first);
        assert_eq!(resolved.executable, exe.canonicalize().unwrap());
        assert!(!serde_json::to_string(&first)
            .unwrap()
            .contains("same name.exe"));

        fs::write(&exe, b"xyz").unwrap();
        assert!(matches!(
            registry.resolve(&first.reference),
            Err(RegistryError::Changed)
        ));
        let second = registry.register(sample(), &exe, &deps).unwrap();
        assert_eq!(second.reference.revision, 2);
        assert_ne!(first.reference.fingerprint, second.reference.fingerprint);
        assert!(registry.resolve(&first.reference).is_err());
        fs::write(&deps[0], b"222").unwrap();
        assert!(matches!(
            registry.resolve(&second.reference),
            Err(RegistryError::Changed)
        ));
        let third = registry.register(sample(), &exe, &deps).unwrap();
        assert_ne!(second.dependencies_digest, third.dependencies_digest);
        assert_eq!(second.executable_digest, third.executable_digest);
        fs::remove_file(&deps[0]).unwrap();
        assert!(matches!(
            registry.resolve(&third.reference),
            Err(RegistryError::Unavailable)
        ));
        drop(registry);
        fs::remove_dir_all(root).unwrap();
    }
}
