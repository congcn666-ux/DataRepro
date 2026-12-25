<div align="center">

# DataRepro

**面向 CSV / Excel 导入器的跨版本数据比对、故障样本自动约简与回归验证工作台**

[English](README.md) | 简体中文

[![Release](https://img.shields.io/github/v/release/congcn666-ux/DataRepro?include_prereleases&style=flat-square&color=1D4ED8)](https://github.com/congcn666-ux/DataRepro/releases)
[![License: MITNC-1.0](https://img.shields.io/badge/License-MITNC--1.0-B91C1C?style=flat-square)](LICENSE)
[![Platform: Windows x64](https://img.shields.io/badge/Platform-Windows%20x64-0F172A?style=flat-square)](#安装与部署)
[![Rust](https://img.shields.io/badge/Rust-1.80%2B-B45309?style=flat-square)](Cargo.toml)
[![Tauri 2](https://img.shields.io/badge/Desktop-Tauri%202%20%2B%20React-0369A1?style=flat-square)](desktop/package.json)

</div>

---

> **DataRepro 解决什么问题？** 把同一份 1,000 行 Excel/CSV 文件分别导入旧版 v1 和新版 v2，两边都提示“导入成功”，库存却少了一条、金额也对不上。**DataRepro** 先精确定位业务键与字段级差异，再自动删去与故障无关的输入行（例如把 1,000 行缩减到仅 2 行最小复现样本），随后在精简样本与全量原表上双重验证修复版本，并支持导出默认遮盖的离线报告或两轮复验后的脱敏副本——全程 100% 本地离线运行，零云端依赖。

## 核心特性

| 能力模块 | 说明 |
|---|---|
| **严格 CSV 与纯值 XLSX 读取** | 固定原始输入字节与物理行号，精准区分前导零货号（`00123` 与 `123`）、十进制金额及四类空值/零语义（无记录 / 空值 / 空串 / 零）；预检阶段自动阻断含公式、宏或外链的 XLSX。 |
| **声明式比较契约与不可变修订** | 统一声明字段映射、复合业务键、十进制舍入与容差、允许变化、忽略字段及独立业务断言（即使两版同时写错也能检出），修改规则自动生成新修订，历史运行随时可回溯。 |
| **双快照与双导入双模式** | 仅有两份导出结果表时直接用**双快照模式**离线比对；具备两版可执行导入器时用**双导入模式**在隔离工作区配对重放，支持指纹防替换、提交验收、超时控制与进程树彻底回收。 |
| **可控故障样本自动约简（Delta Debugging）** | 冻结组合差异目标后，支持分块删行（`chunk`）、逐行删行（`rowwise`）与按受影响键预筛并自动回退全表（`prescreen_chunk`），经逐行 1-最小复检与双轮独立磁盘重放确认稳定复现。 |
| **可迁移回归案例与双范围修复验证** | 将已复验样本连同正向预期和禁止复发条件打包为仅含相对路径与别名的案例包；修复验证严格区分**快速通过（仅精简样本）**与**完整回归通过（精简 + 原表 + 零新错误）**。 |
| **默认脱敏离线报告与副本分享增强** | 默认导出不含原附件、不含原值与本机绝对路径的离线 HTML / JSON 报告；可选按依赖保护策略对非关键列执行样本专用一致替换、剥离工作簿元信息并在两份全新工作区复验两轮后再独立导出。 |
| **桌面工作台 + 自动化 CLI** | Windows 桌面端（Tauri 2 + React，自动识别系统语言并支持在设置中自由切换中英文）与独立命令行工具（`datarepro`）共用同一 Rust 引擎，支持 `--json` / `--events` 输出与标准 CI 退出码（`0`–`4`）。 |

## 界面预览

### 差异工作台与组合目标选择
![DataRepro 差异工作台](docs/assets/workbench-diff.png)

### 自动约简进度、单调收敛曲线与预算耗时分解
![DataRepro 约简进度](docs/assets/workbench-reduce.png)

### 离线脱敏报告导出与制品完整性核验
![DataRepro 历史报告中心](docs/assets/workbench-report.png)

## 安装与部署

DataRepro **全程本地离线运行**——无需联网、无遥测上报、无需外部数据库，终端用户无需预装 Rust、Node.js、Python 或 Java 环境。

### 方式一：Windows x64 离线安装包（推荐）

前往 [GitHub Releases](https://github.com/congcn666-ux/DataRepro/releases) 下载最新分发包：

- `DataRepro_0.1.0_x64-setup.exe` — NSIS 离线安装包（内嵌桌面程序、Microsoft Edge WebView2 x64 离线引导器、内置演示适配器及协议文件）。
- `datarepro-cli-x64.exe` — 独立命令行工具（不依赖 WebView2，可直接用于脚本与 CI）。
- `SHA256SUMS.txt` — 安装包与 CLI 的 SHA-256 校验值清单。

```powershell
# 核对文件 SHA-256
Get-FileHash .\DataRepro_0.1.0_x64-setup.exe -Algorithm SHA256

# 交互安装：双击安装包运行（完整支持中文路径）
# 静默安装 / 覆盖升级（保留已有项目数据与历史索引）：
.\DataRepro_0.1.0_x64-setup.exe /S /D=C:\Tools\DataRepro

# 静默卸载（保留项目目录及 %LOCALAPPDATA%\com.congcn.datarepro 历史数据）：
C:\Tools\DataRepro\uninstall.exe /S
```

### 方式二：独立命令行部署

将 `datarepro-cli-x64.exe` 放到任意目录或加入系统 `PATH` 即可离线调用：

```powershell
.\datarepro-cli-x64.exe version --json
```

### 方式三：从源码构建

**环境要求：**
- Rust `1.80+`（含 `rustfmt`、`clippy`）
- Node.js `20+` / `24+` 与 npm（用于构建桌面前端）
- Windows 10/11 x64 及 MSVC 构建工具（用于打包 Windows 桌面安装包）

```powershell
git clone https://github.com/congcn666-ux/DataRepro.git
cd DataRepro

# 1. 编译核心引擎与独立 CLI
cargo build --release -p datarepro-cli

# 2. 运行引擎轻量检查（格式 + 核心测试）
powershell -NoProfile -File scripts/ci-local.ps1 -Scenario light

# 3. 运行桌面前端单测并构建生产资源
Push-Location desktop
npm ci
npm test
npm run build
Pop-Location

# 4. 封装 Windows x64 NSIS 离线安装包并自动验证安装/升级/卸载保数据
powershell -NoProfile -File scripts/package-windows.ps1
```

## 快速上手

### 桌面端零门槛体验

1. 打开 **DataRepro** 桌面应用。
2. 在启动台点击 **试用示例** 体验离线双快照比对，点击 **试用差异** 体验 1,000 行货号前导零冲突（`123` 与 `00123`）双导入比对与自动约简，或点击 **试用案例与修复** 体验缺陷版、局部修复版与完全修复版的回归对照。
3. 处理自己的业务数据时，选择 **双快照** 直接对比两张结果表，或选择 **双导入** 绑定两版导入器自动定位最小触发样本。

### 命令行常用工作流

```powershell
# 1. 初始化双导入项目
datarepro project init --dir ./my-project --name "inventory-audit" --mode dual --json

# 2. 登记受信的基准版（v1）与待测版（v2）导入器并锁定 SHA-256 指纹
datarepro adapter register --alias importer-v1 --executable ./v1.exe --build-id v1@1.0.0 --format csv --supports-reset --supports-trace --json
datarepro adapter register --alias importer-v2 --executable ./v2.exe --build-id v2@1.1.0 --format csv --supports-reset --supports-trace --json

# 3. 执行跨版本双导入比对
datarepro compare --project ./my-project --input ./orders.csv --seed ./seed.dat `
  --left-adapter ./v1.json --right-adapter ./v2.json --contract ./contract.json --json

# 4. 冻结组合差异目标并自动约简故障输入
datarepro target --project ./my-project --run-id <RUN_ID> --diff-id <DIFF_1> --diff-id <DIFF_2> --json
datarepro reduce --project ./my-project --run-id <RUN_ID> --input ./orders.csv --seed ./seed.dat `
  --left-adapter ./v1.json --right-adapter ./v2.json --strategy prescreen_chunk --json

# 5. 导出默认脱敏离线 HTML + JSON 报告（不含原值、原附件与本机路径）
datarepro report --project ./my-project --run-id <RUN_ID> --out-dir ./reports --format both --json

# 6. 在精简样本与全量原表上验证修复版本
datarepro verify --project ./my-project --pack ./my-project/cases/case_01 --scope full `
  --baseline-adapter ./v1.json --candidate-adapter ./v3-fixed.json --original ./orders.csv --json

# 7. 预览并导出两轮复验通过的脱敏样本副本（可选分享增强）
datarepro sanitize preview --project ./my-project --run-id <RUN_ID> --sample ./reduced.csv --columns customer_name --json
datarepro sanitize export --project ./my-project --run-id <RUN_ID> --sample ./reduced.csv --seed ./seed.dat `
  --left-adapter ./v1.json --right-adapter ./v2.json --columns customer_name --out-dir ./share --include-sample --json
```

### CI 退出码契约

| 退出码 | 含义 |
|---|---|
| `0` | 通过 / 无未批准差异 / 完整修复验证通过 |
| `1` | 确定的业务失败（存在未批准差异、独立阻断规则失败或修复验证未通过） |
| `2` | 参数错误、输入格式不适用、规则冲突或依赖保护拦截 |
| `3` | 执行异常（导入器崩溃、提交未确认或引擎错误） |
| `4` | 结论不完整（预算耗尽、被取消、重放漂移或完整验证缺原件） |

## 项目结构

```text
DataRepro/
├── crates/
│   ├── datarepro-core/            # 纯领域核心：规范值、比较规则、差异归并、分块/预筛搜索、脱敏策略
│   ├── datarepro-app/             # 统一命令信封与版本协议
│   ├── datarepro-infra/           # SQLite 存储、CSV/XLSX 读写、隔离进程管理、报告导出、脱敏复验与导出
│   ├── datarepro-cli/             # 独立命令行工具 (`datarepro`) 与端到端集成测试
│   └── datarepro-sample-adapter/  # 内置 Rust / Python / Java 合成演示与故障注入适配器
├── desktop/
│   ├── src/                       # React + TypeScript 桌面工作台前端与 Vitest 单元测试
│   ├── src-tauri/                 # 受限 Tauri 2 Rust 桥接层与三端一致性测试
│   └── tests/                     # WebView2 冒烟、1280×720@125% 缩放无障碍与安装版验收脚本
├── scripts/                       # 本地 CI (`ci-local.ps1`、`ci-desktop.ps1`) 与 NSIS 打包 (`package-windows.ps1`)
├── docs/                          # 用户手册 (`USER_GUIDE.md`)、数据契约 (`04.md`) 与协议规范 (`contracts/v1.md`)
└── tests/fixtures/synthetic/      # 合成基准数据集（S0–S5）
```

## 安全、隐私与当前版本边界

- **本地离线与零自动外发**：分析、约简、复测与导出均不发起任何网络请求。
- **原件只读保护**：约简与脱敏前后均校验原样本 SHA-256 摘要不变。
- **严禁夸大结论**：预算耗尽不标 100% 完成；快速验证通过不标完整回归通过；脱敏副本剥离工作簿元信息、绝不导出映射表，并明确列出剩余未替换敏感列，绝不宣称已完全匿名。
- **当前版本说明**：`v0.1.0` 为**技术发行候选版（Technical RC）**，完整使用与恢复操作见 [docs/USER_GUIDE.md](docs/USER_GUIDE.md) 与 [CHANGELOG.md](CHANGELOG.md)。

## 参与贡献

欢迎提交 Issue、Bug 反馈、适配示例或 Pull Request，详见 [CONTRIBUTING.md](CONTRIBUTING.md)。

## 许可证

本项目采用 **MIT + NO CLAUDE License（MITNC-1.0）**（[LICENSE](LICENSE)，`SPDX-License-Identifier: LicenseRef-MITNC-1.0`）发布。该协议为**源码可用（Source-Available，非 OSI 认证开源）**许可证：向除 Anthropic, PBC 及其关联方、爬虫与模型训练/评估管线之外的所有个人和组织授予等同 MIT 的免费使用、复制、修改、合并、发布、分发、再许可与商业销售权限，并对被排除方明示保留全部权利（含欧盟 DSM 指令第 4(3) 条文本与数据挖掘保留）。

第三方依赖组件仍遵循其各自原有开源或运行时许可协议，详见 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)。
