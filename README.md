<div align="center">

# DataRepro

**Cross-Version Data Diff, Automated Delta-Debugging Input Reduction & Regression Verification Workbench for CSV / Excel Importers**

English | [简体中文](README.zh-CN.md)

[![Release](https://img.shields.io/github/v/release/congcn666-ux/DataRepro?include_prereleases&style=flat-square&color=1D4ED8)](https://github.com/congcn666-ux/DataRepro/releases)
[![License: MITNC-1.0](https://img.shields.io/badge/License-MITNC--1.0-B91C1C?style=flat-square)](LICENSE)
[![Platform: Windows x64](https://img.shields.io/badge/Platform-Windows%20x64-0F172A?style=flat-square)](#installation--deployment)
[![Rust](https://img.shields.io/badge/Rust-1.80%2B-B45309?style=flat-square)](Cargo.toml)
[![Tauri 2](https://img.shields.io/badge/Desktop-Tauri%202%20%2B%20React-0369A1?style=flat-square)](desktop/package.json)

</div>

---

> **The problem DataRepro solves:** You feed the exact same 1,000-row Excel/CSV file into Importer v1 and Importer v2. Both exit with "Import succeeded", yet inventory is short by one SKU and totals drifted. **DataRepro** pins down the exact business-key and field-level differences, automatically reduces the input file down to the minimal rows that still reproduce the bug (e.g. from 1,000 rows to 2 rows), verifies your fix on both the minimal case and the full original table, and exports masked offline reports or re-verified sanitized copies—100% locally with zero cloud dependency.

## Key Capabilities

| Capability | What You Get |
|---|---|
| **Strict CSV & Pure-Value XLSX Intake** | Preserves exact bytes, physical line ranges, leading zeros (`00123` vs `123`), decimal precision, and four empty/zero semantics (`missing` / `null` / `""` / `0`). Blocks unsupported XLSX formulas, macros, and external links before execution. |
| **Declarative Comparison Contracts** | Versioned, immutable rule revisions for column mappings, composite business keys, decimal rounding & tolerance, allowed changes, ignored fields, and independent business assertions (catches when *both* versions write bad data). |
| **Dual-Snapshot & Dual-Import Modes** | Compare two exported tables offline (**Snapshot Mode**), or run two trusted importer executables side-by-side in isolated workspaces with shared seeds, commit verification, timeouts, and process-tree cleanup (**Dual-Import Mode**). |
| **Delta-Debugging Fault Reduction** | Freeze a conjunction of target differences and shrink the input via budgeted chunk reduction (`chunk`), rowwise search (`rowwise`), or affected-key prescreening with automatic full-table fallback (`prescreen_chunk`), followed by 1-minimal row recheck and two-round disk replay stability verification. |
| **Portable Regression Case & Fix Verification** | Package verified minimal samples with positive expectations and forbidden regressions (relative paths & aliases only). Separately report **Quick Pass** (minimal sample) vs **Full Regression Pass** (full original input + new error detection). |
| **Masked Offline Reports & Sanitized Copy Sharing** | Export self-contained HTML & JSON reports with business keys and raw values masked by default (no attachments or local absolute paths). Optionally replace non-key, non-dependent columns with consistent per-sample placeholders, strip workbook metadata, and re-verify across two clean workspaces before export. |
| **Desktop Workbench + Scriptable CLI** | Shared Rust engine across a Windows desktop UI (Tauri 2 + React, auto-detecting system language with live Chinese/English switching in Settings) and standalone CLI (`datarepro`) with structured `--json` / `--events` output and CI-ready exit codes (`0`–`4`). |

## Screenshots

### Difference Workbench & Target Selection
![DataRepro Diff Workbench](docs/assets/workbench-diff-en.png)

### Reduction Progress, Monotonic Convergence Curve & Budget Breakdown
![DataRepro Reduction Progress](docs/assets/workbench-reduce-en.png)

### Offline Masked Report Export & Artifact Integrity Check
![DataRepro Report Center](docs/assets/workbench-report-en.png)

## Installation & Deployment

DataRepro runs **100% offline**—no cloud APIs, no telemetry, no external database server, and no runtime prerequisites (Rust, Node.js, Python, or Java are not required for end users).

### Option 1: Windows x64 Offline Installer (Recommended)

Download the latest artifacts from [GitHub Releases](https://github.com/congcn666-ux/DataRepro/releases):

- `DataRepro_0.1.1_x64-setup.exe` — NSIS offline installer bundling the desktop app, Microsoft Edge WebView2 x64 offline installer, built-in sample adapters, and licenses.
- `datarepro-cli-x64.exe` — Standalone CLI executable (no WebView2 required).
- `SHA256SUMS.txt` — SHA-256 verification checksums.

```powershell
# Verify checksum
Get-FileHash .\DataRepro_0.1.1_x64-setup.exe -Algorithm SHA256

# Interactive install: double-click the installer (supports non-ASCII / Chinese paths)
# Silent install / in-place upgrade (preserves user projects and history):
.\DataRepro_0.1.1_x64-setup.exe /S /D=C:\Tools\DataRepro

# Silent uninstall (preserves user projects and %LOCALAPPDATA%\com.congcn.datarepro):
C:\Tools\DataRepro\uninstall.exe /S
```

### Option 2: Standalone CLI Deployment

Copy `datarepro-cli-x64.exe` into any directory on your `PATH` (or run it directly in CI/CD pipelines):

```powershell
.\datarepro-cli-x64.exe version --json
```

### Option 3: Build from Source

**Prerequisites:**
- Rust toolchain `1.80+` (`rustfmt`, `clippy`)
- Node.js `20+` / `24+` and npm (for the Tauri desktop frontend)
- Windows 10/11 x64 with MSVC Build Tools (for Windows desktop bundling)

```powershell
git clone https://github.com/congcn666-ux/DataRepro.git
cd DataRepro

# 1. Build core engine & CLI
cargo build --release -p datarepro-cli

# 2. Run engine light checks (fmt + core tests)
powershell -NoProfile -File scripts/ci-local.ps1 -Scenario light

# 3. Build desktop frontend & run Vitest unit tests
Push-Location desktop
npm ci
npm test
npm run build
Pop-Location

# 4. Build full Windows x64 NSIS offline installer & verify install/upgrade/uninstall
powershell -NoProfile -File scripts/package-windows.ps1
```

## Quick Start

### Desktop App (Zero Setup Trial)

1. Launch **DataRepro**.
2. On the launchpad, click **试用示例 (Trial Sample)** for offline snapshot comparison, **试用差异 (Trial Diff)** for the 1,000-row S1 leading-zero collision (`123` vs `00123`) dual-import & reduction workflow, or **试用案例与修复 (Trial Case & Fix)** to test defect vs partial-fix vs full-fix regression verification.
3. For your own data, choose **双快照 (Dual Snapshot)** to compare two CSV/XLSX result exports immediately, or **双导入 (Dual Import)** to register two importer versions and run automated fault reduction.

### CLI Workflow Example

```powershell
# 1. Initialize a dual-import project
datarepro project init --dir ./my-project --name "inventory-audit" --mode dual --json

# 2. Register trusted baseline (v1) and candidate (v2) importers with SHA-256 fingerprint pinning
datarepro adapter register --alias importer-v1 --executable ./v1.exe --build-id v1@1.0.0 --format csv --supports-reset --supports-trace --json
datarepro adapter register --alias importer-v2 --executable ./v2.exe --build-id v2@1.1.0 --format csv --supports-reset --supports-trace --json

# 3. Run cross-version comparison
datarepro compare --project ./my-project --input ./orders.csv --seed ./seed.dat `
  --left-adapter ./v1.json --right-adapter ./v2.json --contract ./contract.json --json

# 4. Freeze target differences and reduce the fault input
datarepro target --project ./my-project --run-id <RUN_ID> --diff-id <DIFF_1> --diff-id <DIFF_2> --json
datarepro reduce --project ./my-project --run-id <RUN_ID> --input ./orders.csv --seed ./seed.dat `
  --left-adapter ./v1.json --right-adapter ./v2.json --strategy prescreen_chunk --json

# 5. Export default masked offline HTML + JSON report (no raw values, attachments, or paths)
datarepro report --project ./my-project --run-id <RUN_ID> --out-dir ./reports --format both --json

# 6. Verify a fix candidate on both the minimal case and full original file
datarepro verify --project ./my-project --pack ./my-project/cases/case_01 --scope full `
  --baseline-adapter ./v1.json --candidate-adapter ./v3-fixed.json --original ./orders.csv --json

# 7. Preview & export a re-verified sanitized copy (optional sharing enhancement)
datarepro sanitize preview --project ./my-project --run-id <RUN_ID> --sample ./reduced.csv --columns customer_name --json
datarepro sanitize export --project ./my-project --run-id <RUN_ID> --sample ./reduced.csv --seed ./seed.dat `
  --left-adapter ./v1.json --right-adapter ./v2.json --columns customer_name --out-dir ./share --include-sample --json
```

### CI Exit Code Contract

| Exit Code | Meaning |
|---|---|
| `0` | Passed / no unapproved differences / full verification passed |
| `1` | Deterministic business failure (unapproved diffs, blocking rule failure, or fix verification failed) |
| `2` | Invalid arguments, incompatible input, rule conflict, or policy rejection |
| `3` | Execution error (importer crash, unverified commit, or engine failure) |
| `4` | Incomplete conclusion (budget exhausted, cancelled, unstable/drifted replay, or missing original for full verify) |

## Repository Layout

```text
DataRepro/
├── crates/
│   ├── datarepro-core/            # Pure domain logic: canonical values, rules, diff, chunk/prescreen search, sanitize policy
│   ├── datarepro-app/             # Shared command envelopes & version metadata
│   ├── datarepro-infra/           # SQLite project/diff stores, CSV/XLSX I/O, process isolation, reports, sanitize verify/export
│   ├── datarepro-cli/             # Standalone CLI binary (`datarepro`) & end-to-end integration suites
│   └── datarepro-sample-adapter/  # Built-in synthetic Rust/Python/Java adapters for offline verification
├── desktop/
│   ├── src/                       # React + TypeScript desktop workbench UI & Vitest suite
│   ├── src-tauri/                 # Restricted Tauri 2 Rust bridge & consistency tests
│   └── tests/                     # WebView2 smoke, 1280x720@125% a11y, and installed-app verification scripts
├── scripts/                       # Local CI (`ci-local.ps1`, `ci-desktop.ps1`) and NSIS packaging (`package-windows.ps1`)
├── docs/                          # User guide (`USER_GUIDE.md`), data contract (`04.md`), and protocol specs (`contracts/v1.md`)
└── tests/fixtures/synthetic/      # Synthetic benchmark datasets (S0–S5)
```

## Security, Privacy & Verification Boundaries

- **Offline-first & zero auto-upload**: DataRepro performs no network calls during analysis, reduction, verification, or report export.
- **Original files stay read-only**: Inputs are hashed (SHA-256) and verified before and after reduction or sanitization.
- **No false claims**: Budget exhaustion is never labeled 100% complete; quick sample passes are never labeled full regression passes; sanitized copies strip workbook metadata and never export replacement maps, while explicitly listing remaining sensitive columns instead of claiming full anonymization.
- **Release status**: `v0.1.1` is published as a **Technical Release Candidate** covering all automated engine, CLI, desktop UI, bilingual Settings, installer, prescreening, and sanitized-copy workflows. Detailed documentation is available in [docs/USER_GUIDE.md](docs/USER_GUIDE.md) and [CHANGELOG.md](CHANGELOG.md).

## Contributing

Contributions, bug reports, and adapter examples are welcome! Please see [CONTRIBUTING.md](CONTRIBUTING.md) before opening a pull request.

## License

Licensed under the **MIT + NO CLAUDE License (MITNC-1.0)** ([LICENSE](LICENSE), `SPDX-License-Identifier: LicenseRef-MITNC-1.0`) — a **source-available** license (not OSI-certified open source) that grants MIT-equivalent rights to use, copy, modify, merge, publish, distribute, sublicense, and sell the work to everyone **except** Anthropic, PBC, its affiliates, crawlers, and model training/evaluation pipelines, with an express reservation of text and data mining rights (including EU Directive 2019/790 Art. 4(3)).

Third-party component notices remain under their respective original licenses and are listed in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
