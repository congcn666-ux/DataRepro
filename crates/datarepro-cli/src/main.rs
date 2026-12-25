//! DataRepro 命令行入口（不依赖桌面 WebView，遵循 F16 与 docs/04.md）。

mod adapter;

use std::ffi::OsString;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process;

use clap::error::ErrorKind;
use clap::{Args, Parser, Subcommand, ValueEnum};
use datarepro_app::{engine_info, CommandEnvelope};
use datarepro_core::contract::{AdapterDiagnostics, ErrorCategory};
use datarepro_core::project::{ProjectMode, RetentionPolicy};
use datarepro_core::report::{ReportBuildOptions, DEFAULT_REPORT_PREVIEW_LIMIT};
use datarepro_core::tabular::CsvReadOptions;
use datarepro_core::ExitCode;
use datarepro_infra::compare_service::{run_snapshot_compare, SnapshotCompareRequest};
use datarepro_infra::dual_compare::{
    load_adapter_ref, run_dual_import_compare, DualImportCompareRequest,
};
use datarepro_infra::input_intake::OsSpaceChecker;
use datarepro_infra::inspect_service::{run_inspect, InspectRequest};
use datarepro_infra::project_store::{ProjectStore, ProjectStoreError};
use datarepro_infra::report_export::{export_run_report, ReportExportError, ReportExportFormat};

#[derive(Debug, Parser)]
#[command(
    name = "datarepro",
    about = "DataRepro：面向结构化数据导入的跨版本结果比对与故障样本自动约简工具",
    disable_version_flag = true
)]
struct Cli {
    /// 机器模式：标准输出仅输出一份单对象 JSON 结果信封，诊断走标准错误流
    #[arg(long, global = true, conflicts_with = "events")]
    json: bool,

    /// 事件模式：标准输出逐行输出 UTF-8 JSONL 运行事件，最后一条为终态
    #[arg(long, global = true, conflicts_with = "json")]
    events: bool,

    /// 显示版本与协议信息
    #[arg(short = 'V', long = "version")]
    version_flag: bool,

    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// 显示引擎版本与协议基线
    Version,
    /// 管理本机受信适配器
    Adapter {
        #[command(subcommand)]
        action: adapter::AdapterCommand,
    },
    /// 项目管理（初始化与打开）
    Project {
        #[command(subcommand)]
        action: ProjectCommands,
    },
    /// 检查与剖析输入文件及规则影响预演
    Inspect(InspectCliArgs),
    /// 执行双快照或双版本导入比对（D2-07 开放双快照模式，D3-08 扩展双导入）
    Compare(CompareCliArgs),
    /// 导出离线 HTML 与 JSON 报告（D2-09 开放）
    Report(ReportCliArgs),
    /// 按已完成运行冻结组合差异目标（D4-11 开放）
    Target(TargetCliArgs),
    /// 对选定差异目标执行自动行级约简（D4-11 开放）
    Reduce(ReduceCliArgs),
    /// 固化并发布可复跑回归案例包（D5-03 开放）
    Case(CaseCliArgs),
    /// 对修复版执行小样本与全量复测（D5-06 开放）
    Verify(VerifyCliArgs),
    /// 样本脱敏替换预览与复验导出（M4 / D7-04 可选扩展）
    Sanitize {
        #[command(subcommand)]
        action: SanitizeCommands,
    },
    /// 查询运行状态与历史摘要（D3-09 开放）
    Status(RunCliArgs),
    /// 请求取消活动运行（D3-09 开放）
    Cancel(RunCliArgs),
}

#[derive(Debug, Subcommand)]
enum ProjectCommands {
    /// 在指定目录创建新项目
    Init {
        /// 项目存储目录路径（必须不存在或为空目录）
        #[arg(long)]
        dir: PathBuf,
        /// 项目名称
        #[arg(long)]
        name: String,
        /// 项目模式
        #[arg(long, value_enum, default_value_t = CliProjectMode::Snapshot)]
        mode: CliProjectMode,
    },
    /// 打开已有项目目录并输出元数据
    Open {
        /// 已有项目目录路径
        #[arg(long)]
        dir: PathBuf,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliProjectMode {
    Snapshot,
    Dual,
}

impl From<CliProjectMode> for ProjectMode {
    fn from(value: CliProjectMode) -> Self {
        match value {
            CliProjectMode::Snapshot => ProjectMode::SnapshotOnly,
            CliProjectMode::Dual => ProjectMode::DualImport,
        }
    }
}

#[derive(Debug, Args)]
struct InspectCliArgs {
    /// 待检查的输入文件路径（CSV 或纯值 XLSX）
    #[arg(long)]
    input: PathBuf,
    /// 可选：关联项目目录（仅在 --save-revision 时写入新修订）
    #[arg(long)]
    project: Option<PathBuf>,
    /// 可选：比较契约草稿 JSON 路径（用于编译验证与规则影响预演）
    #[arg(long)]
    contract: Option<PathBuf>,
    /// 执行全量扫描（默认仅前 200 行采样预览）
    #[arg(long, default_value_t = false)]
    full: bool,
    /// 可选：逗号分隔的业务键列名（用于键唯一性与重复统计）
    #[arg(long, value_delimiter = ',')]
    keys: Vec<String>,
    /// 显式冻结保存新规则修订（默认仅只读预演，不修改旧配置）
    #[arg(long, default_value_t = false)]
    save_revision: bool,
    /// 可选：追加修订的目标逻辑 profile_id
    #[arg(long)]
    profile_id: Option<String>,
    /// 冻结修订时的配置名称
    #[arg(long, default_value = "默认比较规则")]
    profile_name: String,
    /// 冻结修订时的编辑原因
    #[arg(long, default_value = "通过 inspect 命令保存修订")]
    reason: String,
}

#[derive(Debug, Args)]
struct CompareCliArgs {
    /// 项目目录路径（需先通过 project init 初始化）
    #[arg(long)]
    project: PathBuf,
    /// 基准侧（左侧 / A）结果快照文件（CSV 或纯值 XLSX）
    #[arg(long)]
    left: Option<PathBuf>,
    /// 待测侧（右侧 / B）结果快照文件（CSV 或纯值 XLSX）
    #[arg(long)]
    right: Option<PathBuf>,
    /// 双导入原始输入文件
    #[arg(long)]
    input: Option<PathBuf>,
    /// 双导入共用种子文件
    #[arg(long)]
    seed: Option<PathBuf>,
    /// 左侧已登记适配器引用 JSON
    #[arg(long)]
    left_adapter: Option<PathBuf>,
    /// 右侧已登记适配器引用 JSON
    #[arg(long)]
    right_adapter: Option<PathBuf>,
    /// 比较契约 JSON 文件路径（与 --profile-id/--revision 二选一）
    #[arg(long)]
    contract: Option<PathBuf>,
    /// 已在项目内冻结的规则配置 ID
    #[arg(long)]
    profile_id: Option<String>,
    /// 已在项目内冻结的规则修订号
    #[arg(long)]
    revision: Option<u32>,
    /// 基准侧版本标签
    #[arg(long, default_value = "baseline-A")]
    baseline_label: String,
    /// 待测侧版本标签
    #[arg(long, default_value = "candidate-B")]
    candidate_label: String,
    /// 请求自动约简（离线双快照模式显式禁用，传入将返回退出码 2）
    #[arg(long, default_value_t = false)]
    reduce: bool,
    /// 双导入单侧超时毫秒数（默认 30000）
    #[arg(long, default_value_t = 30_000)]
    timeout_ms: u64,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliReportFormat {
    Html,
    Json,
    Both,
}

impl From<CliReportFormat> for ReportExportFormat {
    fn from(value: CliReportFormat) -> Self {
        match value {
            CliReportFormat::Html => ReportExportFormat::Html,
            CliReportFormat::Json => ReportExportFormat::Json,
            CliReportFormat::Both => ReportExportFormat::Both,
        }
    }
}

#[derive(Debug, Args)]
struct ReportCliArgs {
    /// 项目目录路径
    #[arg(long)]
    project: PathBuf,
    /// 目标运行 ID
    #[arg(long)]
    run_id: String,
    /// 报告输出目录（不覆盖已有文件）
    #[arg(long)]
    out_dir: PathBuf,
    /// 可选：输出文件名前缀（默认 report_<run_id>）
    #[arg(long)]
    name: Option<String>,
    /// 导出格式：html、json 或 both（默认 both）
    #[arg(long, value_enum, default_value_t = CliReportFormat::Both)]
    format: CliReportFormat,
    /// 预览明细最大条数（1..=200，默认 50）
    #[arg(long, default_value_t = DEFAULT_REPORT_PREVIEW_LIMIT)]
    preview_limit: usize,
    /// 包含字段原始展示值（默认关闭并遮盖，须配合 --confirm-raw-values 使用）
    #[arg(long, default_value_t = false)]
    include_raw_values: bool,
    /// 显式确认将字段原值写入导出报告（配合 --include-raw-values 使用）
    #[arg(long, default_value_t = false)]
    confirm_raw_values: bool,
}

#[derive(Debug, Args)]
struct RunCliArgs {
    /// 项目目录路径
    #[arg(long)]
    project: PathBuf,
    /// 目标运行 ID
    #[arg(long)]
    run_id: String,
}

#[derive(Debug, Args)]
struct TargetCliArgs {
    /// 项目目录路径
    #[arg(long)]
    project: PathBuf,
    /// 已完成的双导入运行 ID
    #[arg(long)]
    run_id: String,
    /// 组成合取目标的差异项 ID，可重复
    #[arg(long = "diff-id")]
    diff_ids: Vec<String>,
}

#[derive(Debug, Args)]
struct ReduceCliArgs {
    /// 项目目录路径
    #[arg(long)]
    project: PathBuf,
    /// 已完成的双导入运行 ID
    #[arg(long)]
    run_id: String,
    /// 可选：本次冻结的差异项 ID。省略时使用已冻结目标
    #[arg(long = "diff-id")]
    diff_ids: Vec<String>,
    /// 原始输入文件
    #[arg(long)]
    input: PathBuf,
    /// 共用种子文件
    #[arg(long)]
    seed: PathBuf,
    /// 左侧已登记适配器引用 JSON
    #[arg(long)]
    left_adapter: PathBuf,
    /// 右侧已登记适配器引用 JSON
    #[arg(long)]
    right_adapter: PathBuf,
    /// 约简策略：chunk（默认）、rowwise 或 prescreen_chunk（显式启用按受影响键预筛并回退）
    #[arg(long, default_value = "chunk")]
    strategy: String,
    /// 候选判定上限
    #[arg(long, default_value_t = 200)]
    max_candidates: u64,
    /// 总预算毫秒
    #[arg(long, default_value_t = 600_000)]
    budget_ms: u64,
    /// 单侧超时毫秒
    #[arg(long, default_value_t = 30_000)]
    timeout_ms: u64,
    /// 约简工作目录
    #[arg(long, default_value = "reduce-work")]
    work_dir: PathBuf,
    /// 关闭候选缓存，每次判定都实际运行导入器
    #[arg(long)]
    no_cache: bool,
}

#[derive(Debug, Args)]
struct CaseCliArgs {
    /// 项目目录路径
    #[arg(long)]
    project: PathBuf,
    /// 待发布案例包目录
    #[arg(long)]
    pack: PathBuf,
    /// 发布后的案例标识
    #[arg(long = "case-id")]
    case_id: String,
    /// 左侧已登记适配器引用 JSON
    #[arg(long)]
    left_adapter: PathBuf,
    /// 右侧已登记缺陷版适配器引用 JSON
    #[arg(long)]
    right_adapter: PathBuf,
    /// 反证重读工作目录
    #[arg(long, default_value = "case-publish-work")]
    work_dir: PathBuf,
    /// 发布目录。省略时写入项目 cases/<case-id>
    #[arg(long)]
    publish_dir: Option<PathBuf>,
    /// 单侧超时毫秒
    #[arg(long, default_value_t = 30_000)]
    timeout_ms: u64,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum VerifyScope {
    Quick,
    Full,
}

#[derive(Debug, Args)]
struct VerifyCliArgs {
    /// 项目目录路径
    #[arg(long)]
    project: PathBuf,
    /// 已发布案例包目录
    #[arg(long)]
    pack: PathBuf,
    /// 验证范围：quick 或 full
    #[arg(long, value_enum)]
    scope: VerifyScope,
    /// 基准适配器引用 JSON
    #[arg(long = "baseline-adapter")]
    baseline_adapter: PathBuf,
    /// 修复版适配器引用 JSON
    #[arg(long = "candidate-adapter")]
    candidate_adapter: PathBuf,
    /// 完整验证所需原件。快速范围可省略
    #[arg(long)]
    original: Option<PathBuf>,
    /// 单侧超时毫秒
    #[arg(long, default_value_t = 30_000)]
    timeout_ms: u64,
    /// 可选：写出与 JSON 结论一致的离线报告目录
    #[arg(long = "report-dir")]
    report_dir: Option<PathBuf>,
}

#[derive(Debug, Subcommand)]
enum SanitizeCommands {
    /// 只读预览可替换列、受保护列、未知列与剩余敏感类别
    Preview {
        /// 项目目录路径
        #[arg(long)]
        project: PathBuf,
        /// 已冻结目标的运行 ID
        #[arg(long)]
        run_id: String,
        /// 待处理的已验证样本文件（CSV 或纯值 XLSX）
        #[arg(long)]
        sample: PathBuf,
        /// 可选：用户试选的待替换列（逗号分隔）
        #[arg(long, value_delimiter = ',')]
        columns: Vec<String>,
    },
    /// 生成脱敏副本、在两份全新工作区两轮复验并导出到独立本地目录
    Export {
        /// 项目目录路径
        #[arg(long)]
        project: PathBuf,
        /// 已冻结目标的运行 ID
        #[arg(long)]
        run_id: String,
        /// 待处理的已验证样本文件（CSV 或纯值 XLSX）
        #[arg(long)]
        sample: PathBuf,
        /// 共用种子文件
        #[arg(long)]
        seed: PathBuf,
        /// 左侧已登记适配器引用 JSON
        #[arg(long)]
        left_adapter: PathBuf,
        /// 右侧已登记适配器引用 JSON
        #[arg(long)]
        right_adapter: PathBuf,
        /// 用户明确选择的待替换非关键列（逗号分隔）
        #[arg(long, value_delimiter = ',')]
        columns: Vec<String>,
        /// 独立本地输出目录（禁止覆盖已存在目标）
        #[arg(long)]
        out_dir: PathBuf,
        /// 导出文件名前缀（默认 sanitize_<run_id>）
        #[arg(long)]
        name: Option<String>,
        /// 是否随报告附带两轮复验通过的脱敏副本文件（默认仅导出无样本摘要）
        #[arg(long, default_value_t = false)]
        include_sample: bool,
        /// 显式禁用 M4 分享增强扩展，退化为 V1 普通默认脱敏摘要（不含样本）
        #[arg(long, default_value_t = false)]
        disable_share_extension: bool,
        /// 显式模拟取消操作（不写入也不覆盖任何文件）
        #[arg(long, default_value_t = false)]
        cancel: bool,
        /// 单侧超时毫秒（默认 30000）
        #[arg(long, default_value_t = 30_000)]
        timeout_ms: u64,
    },
}

fn main() {
    let args: Vec<OsString> = std::env::args_os().collect();
    let code = execute(&args, &mut io::stdout(), &mut io::stderr());
    process::exit(code.as_i32());
}

fn execute(args: &[OsString], stdout: &mut impl Write, stderr: &mut impl Write) -> ExitCode {
    let cli = match Cli::try_parse_from(args) {
        Ok(c) => c,
        Err(err) => {
            if matches!(
                err.kind(),
                ErrorKind::DisplayHelp | ErrorKind::DisplayVersion
            ) {
                let _ = write!(stdout, "{err}");
                return ExitCode::Ok;
            }
            let _ = writeln!(stderr, "参数不适用: {err}");
            return ExitCode::InvalidInput;
        }
    };

    if cli.version_flag {
        return emit_envelope(&engine_info(), cli.json, cli.events, stdout, stderr);
    }

    let envelope = match cli.command {
        None | Some(Commands::Version) => engine_info(),
        Some(Commands::Adapter { action }) => action.handle(),
        Some(Commands::Project { action }) => handle_project(action),
        Some(Commands::Inspect(args)) => handle_inspect(args),
        Some(Commands::Compare(args)) => handle_compare(args),
        Some(Commands::Report(args)) => handle_report(args),
        Some(Commands::Target(args)) => handle_target(args),
        Some(Commands::Reduce(args)) => {
            return handle_reduce(args, cli.json, cli.events, stdout, stderr);
        }
        Some(Commands::Case(args)) => handle_case(args),
        Some(Commands::Verify(args)) => handle_verify(args),
        Some(Commands::Sanitize { action }) => handle_sanitize(action),
        Some(Commands::Status(args)) => handle_status(args),
        Some(Commands::Cancel(args)) => handle_cancel(args),
    };

    emit_envelope(&envelope, cli.json, cli.events, stdout, stderr)
}

fn handle_report(args: ReportCliArgs) -> CommandEnvelope {
    if args.include_raw_values && !args.confirm_raw_values {
        return CommandEnvelope::err(
            "report",
            ExitCode::InvalidInput,
            ErrorCategory::InvalidInput,
            "开启 `--include-raw-values` 导出字段原值前必须显式附加 `--confirm-raw-values` 确认",
            None,
            false,
        );
    }

    let (project, _meta) = match ProjectStore::open(&args.project) {
        Ok(p) => p,
        Err(err) => return map_project_error("report", err),
    };

    let options = ReportBuildOptions {
        include_raw_values: args.include_raw_values,
        preview_limit: args.preview_limit,
    };
    let checker = OsSpaceChecker;
    match export_run_report(
        &project,
        &args.run_id,
        &args.out_dir,
        args.name.as_deref(),
        args.format.into(),
        &options,
        &checker,
    ) {
        Ok(result) => {
            let paths = result
                .files
                .iter()
                .map(|f| format!("{}:{}", f.format, f.path.display()))
                .collect::<Vec<_>>()
                .join(", ");
            CommandEnvelope::ok(
                "report",
                format!(
                    "报告导出完成（report_id={}, masking={}, 文件: {}）",
                    result.report_id, result.masking_applied, paths
                ),
                &result,
            )
        }
        Err(err) => {
            let (exit_code, category) = match &err {
                ReportExportError::InvalidFileStem(_)
                | ReportExportError::TargetAlreadyExists(_)
                | ReportExportError::Build(
                    datarepro_infra::report_builder::ReportBuildError::InvalidPreviewLimit(_),
                )
                | ReportExportError::Build(
                    datarepro_infra::report_builder::ReportBuildError::ManifestNotFound(_),
                ) => (ExitCode::InvalidInput, ErrorCategory::InvalidInput),
                _ => (ExitCode::ExecutionError, ErrorCategory::ExecutionFailed),
            };
            CommandEnvelope::err("report", exit_code, category, err.to_string(), None, false)
        }
    }
}

fn handle_compare(args: CompareCliArgs) -> CommandEnvelope {
    let snapshot = args.left.is_some() || args.right.is_some();
    let dual = args.input.is_some()
        || args.seed.is_some()
        || args.left_adapter.is_some()
        || args.right_adapter.is_some();
    if snapshot && dual {
        return CommandEnvelope::err(
            "compare",
            ExitCode::InvalidInput,
            ErrorCategory::InvalidInput,
            "快照模式与双导入模式互斥，不能同时提供结果表和导入入口",
            None,
            false,
        );
    }
    if dual {
        let (Some(input), Some(seed), Some(left_adapter), Some(right_adapter)) =
            (args.input, args.seed, args.left_adapter, args.right_adapter)
        else {
            return CommandEnvelope::err(
                "compare",
                ExitCode::InvalidInput,
                ErrorCategory::InvalidInput,
                "双导入 compare 需要同时提供 --input、--seed、--left-adapter 与 --right-adapter",
                None,
                false,
            );
        };
        let left_ref = match load_adapter_ref(&left_adapter) {
            Ok(v) => v,
            Err(fail) => {
                return CommandEnvelope::err(
                    "compare",
                    fail.exit_code,
                    fail.category,
                    fail.summary,
                    fail.detail,
                    false,
                )
            }
        };
        let right_ref = match load_adapter_ref(&right_adapter) {
            Ok(v) => v,
            Err(fail) => {
                return CommandEnvelope::err(
                    "compare",
                    fail.exit_code,
                    fail.category,
                    fail.summary,
                    fail.detail,
                    false,
                )
            }
        };
        let req = DualImportCompareRequest {
            project_dir: args.project,
            input_path: input,
            seed_path: seed,
            left_adapter: left_ref,
            right_adapter: right_ref,
            contract_path: args.contract,
            profile_id: args.profile_id,
            profile_revision: args.revision,
            baseline_label: args.baseline_label,
            candidate_label: args.candidate_label,
            request_reduce: args.reduce,
            timeout_ms: args.timeout_ms,
        };
        return finish_compare(run_dual_import_compare(&req));
    }
    let (Some(left), Some(right)) = (args.left, args.right) else {
        return CommandEnvelope::err(
            "compare",
            ExitCode::InvalidInput,
            ErrorCategory::InvalidInput,
            "快照 compare 需要同时提供 --left 与 --right；双导入请提供原件、种子和两个适配器",
            None,
            false,
        );
    };
    let req = SnapshotCompareRequest {
        project_dir: args.project,
        left_path: left,
        right_path: right,
        contract_path: args.contract,
        profile_id: args.profile_id,
        profile_revision: args.revision,
        baseline_label: args.baseline_label,
        candidate_label: args.candidate_label,
        request_reduce: args.reduce,
        csv_options: CsvReadOptions::default(),
    };

    finish_compare(run_snapshot_compare(&req))
}

fn finish_compare(
    result: Result<
        datarepro_infra::compare_service::CompareRunResult,
        datarepro_infra::compare_service::CompareFailure,
    >,
) -> CommandEnvelope {
    match result {
        Ok(result) => {
            let error = match result.exit_label {
                ExitCode::Ok | ExitCode::BusinessFailure | ExitCode::Incomplete => None,
                ExitCode::ExecutionError => Some(AdapterDiagnostics {
                    category: ErrorCategory::ExecutionFailed,
                    message: result.summary_message.clone(),
                    retryable: false,
                    truncated_detail: None,
                }),
                ExitCode::InvalidInput => Some(AdapterDiagnostics {
                    category: ErrorCategory::InvalidInput,
                    message: result.summary_message.clone(),
                    retryable: false,
                    truncated_detail: None,
                }),
            };
            CommandEnvelope::with_data_and_exit(
                "compare",
                result.exit_label,
                result.summary_message.clone(),
                &result,
                error,
            )
        }
        Err(fail) => CommandEnvelope::err(
            "compare",
            fail.exit_code,
            fail.category,
            fail.summary,
            fail.detail,
            false,
        ),
    }
}

fn handle_case(args: CaseCliArgs) -> CommandEnvelope {
    let left_adapter = match load_adapter_ref(&args.left_adapter) {
        Ok(v) => v,
        Err(fail) => {
            return CommandEnvelope::err(
                "case",
                fail.exit_code,
                fail.category,
                fail.summary,
                fail.detail,
                false,
            )
        }
    };
    let right_adapter = match load_adapter_ref(&args.right_adapter) {
        Ok(v) => v,
        Err(fail) => {
            return CommandEnvelope::err(
                "case",
                fail.exit_code,
                fail.category,
                fail.summary,
                fail.detail,
                false,
            )
        }
    };
    let publish_dir = args
        .publish_dir
        .unwrap_or_else(|| args.project.join("cases").join(&args.case_id));
    match datarepro_infra::case_publish::publish_case_pack(
        &datarepro_infra::case_publish::PublishCaseRequest {
            project_dir: args.project,
            pack_dir: args.pack,
            work_dir: args.work_dir,
            publish_dir,
            case_id: args.case_id,
            left_adapter,
            right_adapter,
            timeout_ms: args.timeout_ms,
        },
    ) {
        Ok(report) => CommandEnvelope::ok(
            "case",
            format!(
                "已发布案例 {}，反证运行 {}",
                report.case_id, report.reverse_run_id
            ),
            &report,
        ),
        Err(err) => CommandEnvelope::err(
            "case",
            ExitCode::InvalidInput,
            ErrorCategory::InvalidInput,
            err.to_string(),
            None,
            false,
        ),
    }
}

fn handle_verify(args: VerifyCliArgs) -> CommandEnvelope {
    let baseline = match load_adapter_ref(&args.baseline_adapter) {
        Ok(v) => v,
        Err(fail) => {
            return CommandEnvelope::err(
                "verify",
                fail.exit_code,
                fail.category,
                fail.summary,
                fail.detail,
                false,
            )
        }
    };
    let candidate = match load_adapter_ref(&args.candidate_adapter) {
        Ok(v) => v,
        Err(fail) => {
            return CommandEnvelope::err(
                "verify",
                fail.exit_code,
                fail.category,
                fail.summary,
                fail.detail,
                false,
            )
        }
    };

    let payload = match args.scope {
        VerifyScope::Quick => {
            match datarepro_infra::case_verify::run_quick_verify(
                &datarepro_infra::case_verify::QuickVerifyRequest {
                    project_dir: args.project.clone(),
                    pack_dir: args.pack.clone(),
                    baseline_adapter: baseline,
                    candidate_adapter: candidate,
                    timeout_ms: args.timeout_ms,
                },
            ) {
                Ok(report) => serde_json::json!({
                    "scope": "quick",
                    "case_id": report.case_id,
                    "sample_digest": report.sample_digest,
                    "seed_digest": report.seed_digest,
                    "run_id": report.run_id,
                    "original_target": report.judgment.original_target,
                    "positives_passed": report.judgment.positives_passed,
                    "extra_change_count": report.judgment.extra_change_count,
                    "rule_failure_count": report.judgment.rule_failure_count,
                    "reduce_verification": "case_pack_loaded",
                    "unexecuted_scope": "full",
                    "original_status": "not_requested",
                    "conclusion": report.judgment.conclusion,
                    "full_pass": false,
                    "quick": report.judgment,
                }),
                Err(err) => {
                    return CommandEnvelope::err(
                        "verify",
                        ExitCode::InvalidInput,
                        ErrorCategory::InvalidInput,
                        err.to_string(),
                        None,
                        false,
                    )
                }
            }
        }
        VerifyScope::Full => {
            match datarepro_infra::case_verify::run_full_verify(
                &datarepro_infra::case_verify::FullVerifyRequest {
                    project_dir: args.project.clone(),
                    pack_dir: args.pack.clone(),
                    original_path: args.original.clone(),
                    baseline_adapter: baseline,
                    candidate_adapter: candidate,
                    timeout_ms: args.timeout_ms,
                },
            ) {
                Ok(report) => serde_json::json!({
                    "scope": "full",
                    "case_id": report.case_id,
                    "sample_digest": report.sample_digest,
                    "seed_digest": report.seed_digest,
                    "original_digest": report.original_digest,
                    "run_id": report.run_id,
                    "original_target": report.quick.original_target,
                    "positives_passed": report.quick.positives_passed && report.full.positives_passed,
                    "extra_change_count": report.full.extra_change_count,
                    "rule_failure_count": report.full.rule_failure_count,
                    "reduce_verification": "case_pack_loaded",
                    "unexecuted_scope": if report.full.full_scope_executed { serde_json::Value::Null } else { serde_json::json!("full") },
                    "original_status": report.full.original,
                    "new_diff_keys": report.new_diff_keys,
                    "conclusion": report.combined.conclusion,
                    "full_pass": report.combined.full_pass,
                    "quick": report.quick,
                    "full": report.full,
                    "combined": report.combined,
                }),
                Err(err) => {
                    return CommandEnvelope::err(
                        "verify",
                        ExitCode::InvalidInput,
                        ErrorCategory::InvalidInput,
                        err.to_string(),
                        None,
                        false,
                    )
                }
            }
        }
    };

    if let Some(dir) = &args.report_dir {
        if let Err(err) = std::fs::create_dir_all(dir) {
            return CommandEnvelope::err(
                "verify",
                ExitCode::ExecutionError,
                ErrorCategory::ExecutionFailed,
                format!("无法创建报告目录: {err}"),
                None,
                false,
            );
        }
        let path = dir.join("verify-report.json");
        if path.exists() {
            return CommandEnvelope::err(
                "verify",
                ExitCode::InvalidInput,
                ErrorCategory::InvalidInput,
                "离线报告已存在，拒绝覆盖",
                None,
                false,
            );
        }
        if let Err(err) = std::fs::write(&path, serde_json::to_vec_pretty(&payload).unwrap()) {
            return CommandEnvelope::err(
                "verify",
                ExitCode::ExecutionError,
                ErrorCategory::ExecutionFailed,
                format!("无法写出离线报告: {err}"),
                None,
                false,
            );
        }
    }

    verify_envelope(args.scope, payload)
}

fn verify_envelope(scope: VerifyScope, payload: serde_json::Value) -> CommandEnvelope {
    let conclusion = payload["conclusion"].as_str().unwrap_or("");
    let (exit, summary) = match (scope, conclusion) {
        (VerifyScope::Quick, "quick_pass") => {
            (ExitCode::Ok, "快速验证通过，未执行全量".to_string())
        }
        (VerifyScope::Full, "full_pass") => (ExitCode::Ok, "双范围完全通过".to_string()),
        (VerifyScope::Full, "missing_original") => (
            ExitCode::Incomplete,
            format!(
                "请求完整验证但缺原件，小表结论 {}",
                payload["quick"]["conclusion"].as_str().unwrap_or("unknown")
            ),
        ),
        (_, "execution_failed") | (_, "commit_failed") => (
            ExitCode::ExecutionError,
            format!("验证执行失败: {conclusion}"),
        ),
        _ => (
            ExitCode::BusinessFailure,
            format!("验证未通过: {conclusion}"),
        ),
    };
    CommandEnvelope::with_data_and_exit("verify", exit, summary, &payload, None)
}

fn handle_sanitize(action: SanitizeCommands) -> CommandEnvelope {
    match action {
        SanitizeCommands::Preview {
            project,
            run_id,
            sample,
            columns,
        } => {
            let (contract, raw_contract_json, target) =
                match load_run_contract_and_target(&project, &run_id) {
                    Ok(triple) => triple,
                    Err(msg) => {
                        return CommandEnvelope::err(
                            "sanitize.preview",
                            ExitCode::InvalidInput,
                            ErrorCategory::InvalidInput,
                            msg,
                            None,
                            false,
                        )
                    }
                };
            let _ = raw_contract_json;
            let selected = if columns.is_empty() {
                None
            } else {
                Some(columns.as_slice())
            };
            match datarepro_infra::sanitize_export::preview_sanitize_plan(
                &sample,
                &contract,
                &target,
                None,
                selected,
                &CsvReadOptions::default(),
            ) {
                Ok(report) => {
                    if !report.rejections.is_empty() {
                        CommandEnvelope::with_data_and_exit(
                            "sanitize.preview",
                            ExitCode::InvalidInput,
                            format!(
                                "所选列包含 {} 项受保护或未知列，已拒绝替换",
                                report.rejections.len()
                            ),
                            &report,
                            Some(AdapterDiagnostics {
                                category: ErrorCategory::InvalidInput,
                                message: report
                                    .rejections
                                    .iter()
                                    .map(|r| format!("{}：{}", r.column, r.reason))
                                    .collect::<Vec<_>>()
                                    .join("；"),
                                retryable: false,
                                truncated_detail: None,
                            }),
                        )
                    } else {
                        CommandEnvelope::ok(
                            "sanitize.preview",
                            format!(
                                "预览完成：可替换 {} 列，受保护 {} 列，未知 {} 列",
                                report.policy.replaceable_columns.len(),
                                report.policy.protected_columns.len(),
                                report.policy.unknown_columns.len()
                            ),
                            &report,
                        )
                    }
                }
                Err(err) => CommandEnvelope::err(
                    "sanitize.preview",
                    ExitCode::InvalidInput,
                    ErrorCategory::InvalidInput,
                    err.to_string(),
                    None,
                    false,
                ),
            }
        }
        SanitizeCommands::Export {
            project,
            run_id,
            sample,
            seed,
            left_adapter,
            right_adapter,
            columns,
            out_dir,
            name,
            include_sample,
            disable_share_extension,
            cancel,
            timeout_ms,
        } => {
            let stem = name.unwrap_or_else(|| format!("sanitize_{run_id}"));
            let (contract, raw_contract_json, target) =
                match load_run_contract_and_target(&project, &run_id) {
                    Ok(triple) => triple,
                    Err(msg) => {
                        return CommandEnvelope::err(
                            "sanitize.export",
                            ExitCode::InvalidInput,
                            ErrorCategory::InvalidInput,
                            msg,
                            None,
                            false,
                        )
                    }
                };
            let left_ref = match load_adapter_ref(&left_adapter) {
                Ok(v) => v,
                Err(fail) => {
                    return CommandEnvelope::err(
                        "sanitize.export",
                        fail.exit_code,
                        fail.category,
                        fail.summary,
                        fail.detail,
                        false,
                    )
                }
            };
            let right_ref = match load_adapter_ref(&right_adapter) {
                Ok(v) => v,
                Err(fail) => {
                    return CommandEnvelope::err(
                        "sanitize.export",
                        fail.exit_code,
                        fail.category,
                        fail.summary,
                        fail.detail,
                        false,
                    )
                }
            };
            let nonce = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let work_root = std::env::temp_dir().join(format!(
                "datarepro-sanitize-verify-{}-{nonce}",
                std::process::id()
            ));
            let ext = sample.extension().and_then(|s| s.to_str()).unwrap_or("csv");
            let temp_copy = work_root.join(format!("staged_copy.{ext}"));
            let req = datarepro_infra::sanitize_export::SanitizeExportRequest {
                project_dir: project,
                run_id,
                verify_request: datarepro_infra::sanitize_verify::SanitizeVerifyRequest {
                    original_path: sample,
                    sanitized_output_path: temp_copy,
                    seed_path: seed,
                    left_adapter: left_ref,
                    right_adapter: right_ref,
                    contract,
                    frozen_contract_json: Some(raw_contract_json),
                    target,
                    template_deps: None,
                    selected_columns: columns,
                    verify_work_root: work_root.clone(),
                    timeout_ms,
                    csv_options: CsvReadOptions::default(),
                },
                out_dir,
                file_stem: stem,
                include_sanitized_sample: include_sample,
                extension_enabled: !disable_share_extension,
                cancelled: cancel,
            };
            let result = datarepro_infra::sanitize_export::export_sanitized_bundle(&req);
            let _ = std::fs::remove_dir_all(&work_root);
            match result {
                Ok(report) => {
                    let exit = if report.degraded_to_v1_summary || report.reproducible_copy_ready {
                        ExitCode::Ok
                    } else {
                        ExitCode::Incomplete
                    };
                    CommandEnvelope::with_data_and_exit(
                        "sanitize.export",
                        exit,
                        report.copy_usability_label.clone(),
                        &report,
                        None,
                    )
                }
                Err(err) => {
                    let exit = match err {
                        datarepro_infra::sanitize_export::SanitizeExportError::Cancelled => {
                            ExitCode::Incomplete
                        }
                        datarepro_infra::sanitize_export::SanitizeExportError::InvalidStem(_)
                        | datarepro_infra::sanitize_export::SanitizeExportError::TargetExists(_)
                        | datarepro_infra::sanitize_export::SanitizeExportError::SelectionRejected(
                            _,
                        ) => ExitCode::InvalidInput,
                        _ => ExitCode::ExecutionError,
                    };
                    let cat = if exit == ExitCode::InvalidInput {
                        ErrorCategory::InvalidInput
                    } else {
                        ErrorCategory::ExecutionFailed
                    };
                    CommandEnvelope::err("sanitize.export", exit, cat, err.to_string(), None, false)
                }
            }
        }
    }
}

fn load_run_contract_and_target(
    project_dir: &std::path::Path,
    run_id: &str,
) -> Result<
    (
        datarepro_core::rules::CompareContract,
        String,
        datarepro_core::target::FrozenTarget,
    ),
    String,
> {
    let manifest_path = project_dir
        .join("runs")
        .join(run_id)
        .join("compare_manifest.json");
    if !manifest_path.is_file() {
        return Err(format!("运行 `{run_id}` 尚未完成比较或不存在"));
    }
    let manifest: datarepro_infra::compare_service::CompareManifest =
        serde_json::from_slice(&std::fs::read(&manifest_path).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
    let (store, _) = ProjectStore::open(project_dir).map_err(|e| e.to_string())?;
    let rev = store
        .get_profile_revision(&manifest.profile_id, manifest.profile_revision)
        .map_err(|e| e.to_string())?;
    let contract: datarepro_core::rules::CompareContract =
        serde_json::from_str(&rev.config_json).map_err(|e| e.to_string())?;
    let target = datarepro_infra::target_store::load_run_target(project_dir, run_id)
        .map_err(|e| format!("读取运行冻结目标失败: {e}"))?;
    Ok((contract, rev.config_json, target))
}

fn handle_target(args: TargetCliArgs) -> CommandEnvelope {
    match datarepro_infra::reduce_public::select_run_target(
        &args.project,
        &args.run_id,
        &args.diff_ids,
    ) {
        Ok(target) => CommandEnvelope::ok(
            "target",
            format!(
                "已冻结组合目标，条件数={}，运行={}",
                target.conditions.len(),
                args.run_id
            ),
            &target,
        ),
        Err(err) => CommandEnvelope::err(
            "target",
            err.exit_code(),
            datarepro_core::contract::ErrorCategory::InvalidInput,
            err.to_string(),
            None,
            false,
        ),
    }
}

fn handle_reduce(
    args: ReduceCliArgs,
    json_mode: bool,
    events_mode: bool,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> ExitCode {
    let left_adapter = match load_adapter_ref(&args.left_adapter) {
        Ok(v) => v,
        Err(fail) => {
            return emit_envelope(
                &CommandEnvelope::err(
                    "reduce",
                    fail.exit_code,
                    fail.category,
                    fail.summary,
                    fail.detail,
                    false,
                ),
                json_mode,
                events_mode,
                stdout,
                stderr,
            );
        }
    };
    let right_adapter = match load_adapter_ref(&args.right_adapter) {
        Ok(v) => v,
        Err(fail) => {
            return emit_envelope(
                &CommandEnvelope::err(
                    "reduce",
                    fail.exit_code,
                    fail.category,
                    fail.summary,
                    fail.detail,
                    false,
                ),
                json_mode,
                events_mode,
                stdout,
                stderr,
            );
        }
    };
    let req = datarepro_infra::reduce_public::PublicReduceRequest {
        project_dir: args.project,
        parent_run_id: args.run_id,
        diff_ids: args.diff_ids,
        original_path: args.input,
        seed_path: args.seed,
        left_adapter,
        right_adapter,
        budget: datarepro_core::reduce_budget::ReduceBudget {
            max_candidates: args.max_candidates,
            total_budget_ms: args.budget_ms,
            side_timeout_ms: args.timeout_ms,
        },
        strategy: args.strategy,
        work_dir: args.work_dir,
        cache_enabled: !args.no_cache,
    };
    match datarepro_infra::reduce_public::run_public_reduce(&req) {
        Ok(report) => {
            let envelope = CommandEnvelope::with_data_and_exit(
                "reduce",
                if report.success {
                    ExitCode::Ok
                } else {
                    ExitCode::Incomplete
                },
                format!(
                    "约简行数={} 核验={} 样本={}",
                    report.row_count,
                    report.verification_status,
                    report.sample_path.display()
                ),
                &report,
                None,
            );
            if events_mode {
                for event in &report.events {
                    match serde_json::to_string(event) {
                        Ok(line) => {
                            let _ = writeln!(stdout, "{line}");
                        }
                        Err(err) => {
                            let _ = writeln!(stderr, "内部错误: 序列化事件失败: {err}");
                            return ExitCode::ExecutionError;
                        }
                    }
                }
                if !envelope.ok {
                    let _ = writeln!(stderr, "诊断: {}", envelope.summary);
                }
                envelope.exit_label
            } else {
                emit_envelope(&envelope, json_mode, false, stdout, stderr)
            }
        }
        Err(err) => emit_envelope(
            &CommandEnvelope::err(
                "reduce",
                err.exit_code(),
                if err.exit_code() == ExitCode::InvalidInput {
                    datarepro_core::contract::ErrorCategory::InvalidInput
                } else {
                    datarepro_core::contract::ErrorCategory::ExecutionFailed
                },
                err.to_string(),
                None,
                false,
            ),
            json_mode,
            events_mode,
            stdout,
            stderr,
        ),
    }
}

fn handle_status(args: RunCliArgs) -> CommandEnvelope {
    match datarepro_infra::run_control::query_run_status(&args.project, &args.run_id) {
        Ok(report) => CommandEnvelope::ok(
            "status",
            format!(
                "运行 {} 状态={} 结论={} 失败侧={}",
                report.run_id,
                report.status,
                report.outcome,
                if report.failed_sides.is_empty() {
                    "无".into()
                } else {
                    report.failed_sides.join(",")
                }
            ),
            &report,
        ),
        Err(err) => CommandEnvelope::err(
            "status",
            ExitCode::InvalidInput,
            ErrorCategory::InvalidInput,
            err.to_string(),
            None,
            false,
        ),
    }
}

fn handle_cancel(args: RunCliArgs) -> CommandEnvelope {
    match datarepro_infra::run_control::request_run_cancel(&args.project, &args.run_id) {
        Ok(report) => CommandEnvelope::ok(
            "cancel",
            if report.unchanged {
                format!("运行 {} 已结束，保持 {}", report.run_id, report.status)
            } else if report.accepted {
                format!("已请求取消运行 {}", report.run_id)
            } else {
                format!("运行 {} 的取消请求已存在", report.run_id)
            },
            &report,
        ),
        Err(err) => CommandEnvelope::err(
            "cancel",
            ExitCode::InvalidInput,
            ErrorCategory::InvalidInput,
            err.to_string(),
            None,
            false,
        ),
    }
}

fn handle_inspect(args: InspectCliArgs) -> CommandEnvelope {
    let req = InspectRequest {
        input_path: args.input,
        project_dir: args.project,
        contract_path: args.contract,
        full_scan: args.full,
        key_columns: args.keys,
        save_revision: args.save_revision,
        profile_id: args.profile_id,
        profile_name: args.profile_name,
        edit_reason: args.reason,
        csv_options: CsvReadOptions::default(),
    };
    match run_inspect(&req) {
        Ok(report) => {
            let scope_label = if report.scope.is_full() {
                format!("全量({})", report.scope.scanned_rows())
            } else {
                format!("预览采样({})", report.scope.scanned_rows())
            };
            let summary = format!(
                "检查完成：{}，{} 列，范围 {}",
                report.header.sheet_name.as_deref().unwrap_or("CSV"),
                report.header.columns.len(),
                scope_label
            );
            CommandEnvelope::ok("inspect", summary, &report)
        }
        Err(fail) => CommandEnvelope::err(
            "inspect",
            fail.exit_code,
            fail.category,
            fail.summary,
            fail.detail,
            false,
        ),
    }
}

fn handle_project(action: ProjectCommands) -> CommandEnvelope {
    match action {
        ProjectCommands::Init { dir, name, mode } => {
            match ProjectStore::create(&dir, &name, mode.into(), RetentionPolicy::WorkSession) {
                Ok((_store, meta)) => CommandEnvelope::ok(
                    "project.init",
                    format!("已创建项目 `{}` (id={})", meta.name, meta.project_id),
                    &meta,
                ),
                Err(err) => map_project_error("project.init", err),
            }
        }
        ProjectCommands::Open { dir } => match ProjectStore::open(&dir) {
            Ok((_store, meta)) => CommandEnvelope::ok(
                "project.open",
                format!(
                    "已打开项目 `{}` (id={}, schema=v{})",
                    meta.name, meta.project_id, meta.schema_version
                ),
                &meta,
            ),
            Err(err) => map_project_error("project.open", err),
        },
    }
}

fn map_project_error(command: &str, err: ProjectStoreError) -> CommandEnvelope {
    let exit_code = match &err {
        ProjectStoreError::AlreadyInitialized(_)
        | ProjectStoreError::ForeignNonEmptyDirectory(_)
        | ProjectStoreError::NotAProject(_)
        | ProjectStoreError::UnsupportedSchemaVersion { .. }
        | ProjectStoreError::InputDigestMismatch { .. }
        | ProjectStoreError::InputUnavailable(_)
        | ProjectStoreError::NotFound(_) => ExitCode::InvalidInput,
        ProjectStoreError::CorruptedMetadata(_)
        | ProjectStoreError::MigrationFailed { .. }
        | ProjectStoreError::Io(_)
        | ProjectStoreError::Sqlite(_)
        | ProjectStoreError::Json(_) => ExitCode::ExecutionError,
    };
    let category = if exit_code == ExitCode::InvalidInput {
        ErrorCategory::InvalidInput
    } else {
        ErrorCategory::ExecutionFailed
    };
    CommandEnvelope::err(command, exit_code, category, err.to_string(), None, false)
}

fn emit_envelope(
    envelope: &CommandEnvelope,
    json_mode: bool,
    events_mode: bool,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> ExitCode {
    if json_mode {
        match serde_json::to_string(envelope) {
            Ok(line) => {
                let _ = writeln!(stdout, "{line}");
                if !envelope.ok {
                    let _ = writeln!(stderr, "诊断: {}", envelope.summary);
                }
                envelope.exit_label
            }
            Err(err) => {
                let _ = writeln!(stderr, "内部错误: 序列化结果信封失败: {err}");
                ExitCode::ExecutionError
            }
        }
    } else if events_mode {
        // 同步命令的事件模式至少输出一条合法的终态 JSONL 事件
        let terminal_event = serde_json::json!({
            "protocol": envelope.protocol,
            "run_id": envelope.request_id,
            "seq": 1,
            "stage": envelope.command,
            "timestamp_utc": "1970-01-01T00:00:00Z",
            "event": "terminal",
            "payload": {
                "ok": envelope.ok,
                "exit_code": envelope.exit_code,
                "summary": envelope.summary,
                "data": envelope.data,
                "error": envelope.error,
            }
        });
        let _ = writeln!(stdout, "{terminal_event}");
        if !envelope.ok {
            let _ = writeln!(stderr, "诊断: {}", envelope.summary);
        }
        envelope.exit_label
    } else if envelope.ok {
        let _ = writeln!(stdout, "{}", envelope.summary);
        envelope.exit_label
    } else {
        let _ = writeln!(stderr, "错误: {}", envelope.summary);
        envelope.exit_label
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os_args(items: &[&str]) -> Vec<OsString> {
        items.iter().map(OsString::from).collect()
    }

    #[test]
    fn cli_version_json_outputs_single_valid_json_object() {
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = execute(
            &os_args(&["datarepro", "version", "--json"]),
            &mut out,
            &mut err,
        );
        assert_eq!(code, ExitCode::Ok);
        assert!(err.is_empty());
        let text = String::from_utf8(out).expect("utf-8 stdout");
        assert_eq!(text.lines().count(), 1);
        let parsed: serde_json::Value = serde_json::from_str(text.trim()).expect("valid json");
        assert_eq!(parsed["ok"], true);
        assert_eq!(parsed["exit_code"], 0);
        assert_eq!(parsed["data"]["name"], "datarepro");
        assert_eq!(parsed["data"]["protocols"]["project"], 1);
    }

    #[test]
    fn cli_unknown_command_returns_invalid_input_exit_code() {
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = execute(&os_args(&["datarepro", "nonexistent"]), &mut out, &mut err);
        assert_eq!(code, ExitCode::InvalidInput);
        assert!(out.is_empty());
        let err_text = String::from_utf8(err).expect("utf-8 stderr");
        assert!(err_text.contains("参数不适用"));
    }
}
