# DataRepro 开发与验证说明

[项目总览](../README.md) · [接手现场](../HANDOFF.md) · [开发总清单](tasks/progress.md) · [架构与分层](03.md)

本页登记本仓库实测可用的工具链、目录边界与验证命令。后续任务沿用此基线，变动时同步更新。

## 1. 已验证环境基线

- **操作系统**：Windows x64（PowerShell 5.1）
- **Git 根目录**：`F:/code/DataRepro`（远端 `origin` 指向 `https://github.com/congcn666-ux/DataRepro.git`）
- **Rust 工具链**：`stable-x86_64-pc-windows-msvc`（锁定由 `rust-toolchain.toml` 与 `Cargo.lock` 管理）
  - 实测版本：`rustc 1.97.1 (8bab26f4f 2026-07-14)`、`cargo 1.97.1 (c980f4866 2026-06-30)`
  - 已装组件：`rustfmt`、`clippy`、`rust-std`、`rust-src`
- **Windows C++ / MSVC 工具链**：Visual Studio Community 2026 (`18.11.0+12306.390`，安装路径 `F:\visual studio\product`)
- **辅助工具（桌面与互操作阶段使用）**：Node.js `v24.22.3`、npm `12.0.2`、Python `3.11.9`

### 缺依赖时的常见诊断

- 若编译报错 `linker 'link.exe' not found`，说明当前终端无法定位 Visual Studio C++ 构建工具或 MSVC 链接器；请确认已安装“使用 C++ 的桌面开发”工作负载，或在具备正常注册表/VS 目录访问权限的终端中执行。
- 若因新增依赖需要更新 `Cargo.lock`，执行 `cargo fetch` 后再运行 `--locked` 命令，避免无意漂移锁文件。

## 2. Cargo Workspace 结构

| Crate | 路径 | 职责与依赖边界 |
|---|---|---|
| `datarepro-core` | `crates/datarepro-core` | 纯领域模型、协议常量、规则、差异与约简算法。禁止依赖 Tauri、数据库、文件、网络、进程或系统时间 |
| `datarepro-app` | `crates/datarepro-app` | 应用服务与端口抽象，编排项目、比对、约简、验证与导出，为 CLI 和桌面共用 |
| `datarepro-infra` | `crates/datarepro-infra` | 基础设施实现（文件解析、SQLite、进程隔离、制品发布与报告） |
| `datarepro-cli` | `crates/datarepro-cli` | 命令行二进制 `datarepro`，不依赖桌面 WebView |

## 3. 标准验证命令

以下所有命令均在仓库根目录执行（PowerShell 5.1）：

```powershell
# 1. 格式检查
cargo fmt --all -- --check

# 2. 静态检查（零警告）
cargo clippy --workspace --all-targets --locked -- -D warnings

# 3. 锁定构建
cargo build --locked

# 4. 完整单元与集成测试回归
cargo test --locked

# 5. 定向单测示例（按 crate 或测试名过滤）
cargo test --locked -p datarepro-core
cargo test --locked -p datarepro-cli --test smoke

# 6. CLI 最小冒烟（无需桌面）
cargo run --locked -p datarepro-cli -- version --json

# 7. 本地可重跑 CI
powershell -NoProfile -File scripts/ci-local.ps1 -Scenario light
powershell -NoProfile -File scripts/ci-local.ps1 -Scenario engine
powershell -NoProfile -File scripts/ci-local.ps1 -Scenario full
```

推送非 main 分支时，GitHub Actions 运行格式和核心测试。PR 与 main 运行完整引擎回归。工作流文件为 `.github/workflows/ci.yml`。D6 再加入 Vitest 和 Windows 桌面验证。

## 4. 含空格干净目录复测命令

```powershell
$dst = Join-Path $env:TEMP ("DataRepro Clean Space " + $PID)
$tar = "$dst.tar"
New-Item -ItemType Directory -Path $dst -Force | Out-Null
git archive --format=tar -o $tar HEAD
tar -xf $tar -C $dst
Push-Location $dst
cargo build --locked
cargo test --locked
Pop-Location
Remove-Item -Force $tar
Remove-Item -Recurse -Force $dst
```

> 仓库严禁提交 `target/`、运行数据库、客户附件及私有日志，仅允许在 `tests/fixtures/synthetic/` 下存放经审核的合成样例。
