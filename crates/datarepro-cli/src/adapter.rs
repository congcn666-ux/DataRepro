//! 显式本机登记与只读指纹核对，不启动用户程序。
use clap::{Subcommand, ValueEnum};
use datarepro_app::CommandEnvelope;
use datarepro_core::{contract::ErrorCategory, ExitCode, ADAPTER_PROTOCOL_VERSION};
use datarepro_infra::adapter_registry::{
    AdapterFormat, AdapterRef, AdapterRegistry, AdapterSpec, Registration, RegistryError,
};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum Format {
    Csv,
    Xlsx,
}

#[derive(Debug, Subcommand)]
pub enum AdapterCommand {
    /// 在本机登记已信任的程序及全部依赖，不执行程序
    Register {
        #[arg(long)]
        alias: String,
        #[arg(long)]
        executable: PathBuf,
        #[arg(long)]
        build_id: String,
        /// 需一并核对的依赖文件，可重复指定
        #[arg(long)]
        dependency: Vec<PathBuf>,
        #[arg(long, value_enum, value_delimiter = ',', required = true)]
        format: Vec<Format>,
        /// 仅允许变量名，不填写变量值
        #[arg(long, value_delimiter = ',')]
        allow_env: Vec<String>,
        #[arg(long)]
        supports_reset: bool,
        #[arg(long)]
        supports_trace: bool,
    },
    /// 校验冻结引用文件（register --json 返回的 data.reference 对象）
    Check {
        #[arg(long)]
        reference: PathBuf,
    },
}

impl AdapterCommand {
    fn apply(self) -> Result<Registration, RegistryError> {
        match self {
            Self::Register {
                alias,
                executable,
                build_id,
                dependency,
                format,
                allow_env,
                supports_reset,
                supports_trace,
            } => {
                let spec = AdapterSpec {
                    alias,
                    protocol: ADAPTER_PROTOCOL_VERSION,
                    build_id,
                    formats: format
                        .into_iter()
                        .map(|f| match f {
                            Format::Csv => AdapterFormat::Csv,
                            Format::Xlsx => AdapterFormat::Xlsx,
                        })
                        .collect(),
                    allowed_env: allow_env.into_iter().collect(),
                    supports_reset,
                    supports_trace,
                };
                AdapterRegistry::open_user()?.register(spec, &executable, &dependency)
            }
            Self::Check { reference } => {
                let bytes = std::fs::read(reference)?;
                let pin: AdapterRef = serde_json::from_slice(&bytes).map_err(|_| {
                    RegistryError::Invalid("引用文件仅接受 alias、revision、fingerprint")
                })?;
                Ok(AdapterRegistry::open_user()?.resolve(&pin)?.registration)
            }
        }
    }

    pub fn handle(self) -> CommandEnvelope {
        let name = match self {
            Self::Register { .. } => "adapter.register",
            Self::Check { .. } => "adapter.check",
        };
        match self.apply() {
            Ok(info) => CommandEnvelope::ok(
                name,
                format!(
                    "{} 修订 {}，指纹 {}，未执行程序",
                    info.reference.alias, info.reference.revision, info.reference.fingerprint
                ),
                &info,
            ),
            Err(err) => {
                let (exit, category) = match err {
                    RegistryError::Invalid(_)
                    | RegistryError::Unknown
                    | RegistryError::Changed
                    | RegistryError::Unavailable => {
                        (ExitCode::InvalidInput, ErrorCategory::InvalidInput)
                    }
                    _ => (ExitCode::ExecutionError, ErrorCategory::ExecutionFailed),
                };
                CommandEnvelope::err(name, exit, category, err.to_string(), None, false)
            }
        }
    }
}
