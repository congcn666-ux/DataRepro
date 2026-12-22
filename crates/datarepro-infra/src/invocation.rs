//! 一次调用独占一个目录。输入只读，种子允许导入器原地修改。
use crate::adapter_registry::{AdapterFormat, AdapterRef, AdapterRegistry, RegistryError};
use crate::hash::sha256_file_prefixed;
use chrono::{DateTime, Utc};
use datarepro_core::contract::{AdapterRequest, NegotiatedVersion, ProtocolVersion};
use std::{
    collections::{BTreeMap, BTreeSet},
    process::{Command, Stdio},
};
use std::{
    fs::{self, File},
    io::{self, Write},
    path::{Path, PathBuf},
};
use thiserror::Error;
use uuid::Uuid;

#[derive(Debug, Error)]
pub enum InvocationError {
    #[error(transparent)]
    Registry(#[from] RegistryError),
    #[error("调用参数无效：{0}")]
    Invalid(&'static str),
    #[error("{0}与冻结摘要不一致，拒绝继续")]
    Changed(&'static str),
    #[error("无法核对{0}摘要")]
    Digest(&'static str),
    #[error("准备调用目录失败：{0}")]
    Io(#[from] io::Error),
    #[error("写入调用清单失败：{0}")]
    Json(#[from] serde_json::Error),
}

struct Source {
    path: PathBuf,
    digest: String,
    label: &'static str,
}

impl Source {
    fn freeze(path: &Path, label: &'static str) -> Result<Self, InvocationError> {
        let path = path.canonicalize()?;
        if !path.is_file() {
            return Err(InvocationError::Invalid("输入与种子必须是普通文件"));
        }
        let digest = sha256_file_prefixed(&path).map_err(|_| InvocationError::Digest(label))?;
        Ok(Self {
            path,
            digest,
            label,
        })
    }
    fn check(&self, file: &Path) -> Result<(), InvocationError> {
        if !file.is_file()
            || sha256_file_prefixed(file).map_err(|_| InvocationError::Digest(self.label))?
                != self.digest
        {
            return Err(InvocationError::Changed(self.label));
        }
        Ok(())
    }
    fn copy_to(&self, dest: &Path) -> Result<(), InvocationError> {
        self.check(&self.path)?;
        // 不沿用原件的只读属性，不创建硬链接。
        let mut copy = File::create_new(dest)?;
        io::copy(&mut File::open(&self.path)?, &mut copy)?;
        copy.sync_all()?;
        drop(copy);
        self.check(dest)?;
        self.check(&self.path)
    }
}

/// A、B 以及同一候选的重跑共享同一个冻结对象。
pub struct FrozenInputs {
    input: Source,
    seed: Source,
    extension: &'static str,
}

impl FrozenInputs {
    pub fn freeze(input: &Path, seed: &Path) -> Result<Self, InvocationError> {
        let extension = match input.extension().and_then(|v| v.to_str()) {
            Some(s) if s.eq_ignore_ascii_case("csv") => "csv",
            Some(s) if s.eq_ignore_ascii_case("xlsx") => "xlsx",
            _ => return Err(InvocationError::Invalid("仅支持 CSV 或 XLSX 输入")),
        };
        Ok(Self {
            input: Source::freeze(input, "输入")?,
            seed: Source::freeze(seed, "种子")?,
            extension,
        })
    }

    pub fn input_digest(&self) -> &str {
        &self.input.digest
    }
    pub fn seed_digest(&self) -> &str {
        &self.seed.digest
    }

    pub fn prepare(
        &self,
        project_root: &Path,
        profile_ref: &str,
        deadline: DateTime<Utc>,
    ) -> Result<InvocationWorkspace, InvocationError> {
        if profile_ref.trim().is_empty() {
            return Err(InvocationError::Invalid("需要冻结配置引用"));
        }
        let project = project_root.canonicalize()?;
        let work = project.join("work");
        if work.canonicalize()? != work || work.symlink_metadata()?.is_symlink() {
            return Err(InvocationError::Invalid("项目工作目录不能重定向"));
        }
        let id = format!("inv_{}", Uuid::new_v4().simple());
        let root = work.join(&id);
        fs::create_dir(&root)?;
        let prepare = || -> Result<_, InvocationError> {
            for name in ["work", "output", "tmp", "inbox"] {
                fs::create_dir(root.join(name))?;
            }
            let input = root.join(format!("input.{}", self.extension));
            let seed = root.join("seed.dat");
            self.input.copy_to(&input)?;
            self.seed.copy_to(&seed)?;
            let request = AdapterRequest {
                protocol: NegotiatedVersion(ProtocolVersion::v1()),
                invocation_id: id,
                input_path: path_text(&input)?,
                seed_ref: path_text(&seed)?,
                output_dir: path_text(&root.join("output"))?,
                work_dir: path_text(&root.join("work"))?,
                profile_ref: profile_ref.to_owned(),
                deadline_utc: deadline.to_rfc3339(),
            };
            let mut file = File::create_new(root.join("request.json"))?;
            file.write_all(&serde_json::to_vec_pretty(&request)?)?;
            file.sync_all()?;
            let mut perms = input.metadata()?.permissions();
            perms.set_readonly(true);
            fs::set_permissions(input, perms)?;
            Ok(InvocationWorkspace {
                root: root.clone(),
                request,
                input_digest: self.input.digest.clone(),
                seed_digest: self.seed.digest.clone(),
            })
        };
        let result = prepare();
        if result.is_err() {
            // 仅撤销本次 create_dir 成功、尚未交给适配器的私有目录。
            fs::remove_dir_all(&root)?;
        }
        result
    }
}

fn path_text(path: &Path) -> Result<String, InvocationError> {
    path.to_str()
        .map(str::to_owned)
        .ok_or(InvocationError::Invalid("请求路径无法编码为 UTF-8"))
}

pub struct InvocationWorkspace {
    root: PathBuf,
    request: AdapterRequest,
    input_digest: String,
    seed_digest: String,
}

impl InvocationWorkspace {
    pub fn root(&self) -> &Path {
        &self.root
    }
    pub fn request(&self) -> &AdapterRequest {
        &self.request
    }
    pub fn request_path(&self) -> PathBuf {
        self.root.join("request.json")
    }
    pub fn input_digest(&self) -> &str {
        &self.input_digest
    }
    pub fn seed_digest(&self) -> &str {
        &self.seed_digest
    }
}

/// 可留档的调用起点，只记录变量名，不记录传入的测试值。
#[derive(serde::Serialize)]
struct InitialConditions<'a> {
    invocation_id: &'a str,
    adapter: &'a AdapterRef,
    input_digest: &'a str,
    seed_digest: &'a str,
    locale: &'static str,
    timezone: &'static str,
    random_seed: u64,
    allowed_env: &'a BTreeSet<String>,
    provided_names: Vec<&'a String>,
    limitations: [&'static str; 3],
}

impl InvocationWorkspace {
    /// 仅接收调用端显式给出的本地测试变量，项目不得指定这些值。
    /// 生成命令后保留调用起点文件，禁止复用该目录准备第二次启动。
    pub fn prepare_command(
        &self,
        reference: &AdapterRef,
        random_seed: u64,
        test_env: &BTreeMap<String, String>,
    ) -> Result<Command, InvocationError> {
        if self.root.join("QUARANTINED").try_exists()? {
            return Err(InvocationError::Invalid("工作区已隔离，禁止复用"));
        }
        let adapter = AdapterRegistry::resolve_user(reference)?;
        let spec = &adapter.registration.spec;
        if !spec.supports_reset {
            return Err(InvocationError::Invalid(
                "适配器未声明可重置，仅支持离线快照",
            ));
        }
        let format = if self.request.input_path.ends_with(".csv") {
            AdapterFormat::Csv
        } else {
            AdapterFormat::Xlsx
        };
        if !spec.formats.contains(&format) {
            return Err(InvocationError::Invalid("适配器未登记该输入格式"));
        }
        let mut names = BTreeSet::new();
        for (name, value) in test_env {
            let key = name.to_ascii_uppercase();
            if !spec.allowed_env.contains(name)
                || key.starts_with("DATAREPRO_")
                || matches!(
                    key.as_str(),
                    "SYSTEMROOT" | "TEMP" | "TMP" | "TMPDIR" | "TZ" | "LANG" | "LC_ALL" | "PATH"
                )
                || !names.insert(key)
                || value.contains('\0')
            {
                return Err(InvocationError::Invalid(
                    "测试变量未登记、重复或占用保留名称",
                ));
            }
        }
        let req: AdapterRequest = serde_json::from_slice(&fs::read(self.request_path())?)?;
        if req != self.request {
            return Err(InvocationError::Changed("请求清单"));
        }
        for (path, digest, label) in [
            (&req.input_path, &self.input_digest, "输入副本"),
            (&req.seed_ref, &self.seed_digest, "种子副本"),
        ] {
            if sha256_file_prefixed(Path::new(path)).map_err(|_| InvocationError::Digest(label))?
                != *digest
            {
                return Err(InvocationError::Changed(label));
            }
        }
        let start = InitialConditions {
            invocation_id: &req.invocation_id,
            adapter: reference,
            input_digest: &self.input_digest,
            seed_digest: &self.seed_digest,
            locale: "C",
            timezone: "UTC",
            random_seed,
            allowed_env: &spec.allowed_env,
            provided_names: test_env.keys().collect(),
            limitations: [
                "系统时钟与进程调度无法冻结",
                "区域、时区与随机种子需导入器遵守环境约定",
                "测试收件箱不能阻止受信程序访问外部服务",
            ],
        };
        let mut cmd = Command::new(adapter.executable);
        cmd.current_dir(&req.work_dir)
            .stdin(Stdio::null())
            .env_clear();
        #[cfg(windows)]
        if let Some(root) = std::env::var_os("SystemRoot") {
            cmd.env("SystemRoot", root);
        }
        for key in ["TEMP", "TMP", "TMPDIR"] {
            cmd.env(key, self.root.join("tmp"));
        }
        cmd.env("TZ", start.timezone)
            .env("LANG", start.locale)
            .env("LC_ALL", start.locale)
            .env("DATAREPRO_RANDOM_SEED", random_seed.to_string())
            .env("DATAREPRO_TEST_INBOX", self.root.join("inbox"))
            .envs(test_env);
        let mut file = File::create_new(self.root.join("initial.json"))?;
        file.write_all(&serde_json::to_vec_pretty(&start)?)?;
        file.sync_all()?;
        Ok(cmd)
    }
}
