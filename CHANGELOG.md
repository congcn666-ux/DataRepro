# Changelog

All notable changes to DataRepro are documented in this file.

## [0.1.1] - 2026-12-25 (Technical Release Candidate)

### Added
- **Bilingual Desktop UI & In-App Settings**: Automatically detects the OS display language on launch (Simplified Chinese for `zh*` locales, English for all other locales) and adds a **Settings** modal accessible from both the launchpad and workspace topbar for instant live switching between **Follow System**, **简体中文**, and **English** with `localStorage` persistence.

### Changed
- **License**: Switched project licensing to **MIT + NO CLAUDE License (MITNC-1.0)** (`LicenseRef-MITNC-1.0`, source-available; see `LICENSE`), updated Cargo (`license-file`), npm, Tauri NSIS bundler resources, and documentation.
- **Repository Hygiene**: Expanded `.gitignore` and removed internal planning/workflow artifacts from public Git tracking while keeping user manuals, data contracts, protocol specs, and release assets clean.

## [0.1.0] - 2026-12-25 (Technical Release Candidate)

### Added
- **Data Intake & Declarative Rules**:
  - Streaming CSV parser with UTF-8/BOM and physical line range tracking; strict pure-value XLSX preflight & reader blocking formulas, macros, and external links.
  - Declarative comparison contract compiler with immutable rule revisions, composite business keys, decimal rounding/tolerance, allowed changes, ignored fields, and independent business assertions.
- **Cross-Version Comparison (Snapshot & Dual-Import)**:
  - Streaming SQLite-backed merge comparator with ambiguity group isolation, invalid-key conservation, and cursor-paginated diff storage.
  - Trusted adapter registry with SHA-256 binary fingerprint pinning, isolated workspaces, seed isolation, commit manifest verification, timeouts, cancellation, and process-tree cleanup.
- **Automated Fault Input Reduction (Delta Debugging)**:
  - Source-row tracing, conjunction target freezing, three-state verdict (`Hit` / `Miss` / `Unknown`), budgeted chunk reduction (`chunk`), rowwise search (`rowwise`), and optional affected-key prescreening with automatic full-table fallback (`prescreen_chunk`).
  - 1-minimal single-row recheck, two-round disk replay stability verification, persistent JSONL event streaming, and checkpoint recovery.
- **Regression Case Packaging & Fix Verification**:
  - Portable relative-path case packs with positive expectations, forbidden regressions, and defect-version reverse checking.
  - Dual-scope fix verification cleanly separating Quick Pass (minimal sample) and Full Regression Pass (original full input + new error detection).
- **Masked Offline Reports & Sanitized Copy Sharing**:
  - Default-masked offline HTML & JSON reports excluding raw values, source attachments, and absolute local paths, with overwrite protection and missing-artifact pinpointing.
  - Optional column dependency analysis (`replaceable` / `protected` / `unknown`), memory-only per-sample consistent replacement, pure-data CSV/XLSX rebuild stripping workbook metadata, two-round isolated replay re-verification, leak-blocking delivery audit, and clean degradation to V1 summary when disabled.
- **Windows x64 Desktop Workbench & Offline Distribution**:
  - Redesigned Precision Slate Tauri 2 + React desktop workbench with launchpad, workflow sidebar, virtualized diff workbench, monotonic reduction curve, case library, report center, sanitized sharing center, and automatic OS-locale detection with live Chinese / English switching in Settings.
  - Windows x64 NSIS offline installer (`DataRepro_0.1.0_x64-setup.exe`) bundling WebView2 offline installer and built-in sample adapters, plus standalone `datarepro-cli-x64.exe`.

### Licensing
- Licensed under **MIT + NO CLAUDE License (MITNC-1.0)** (`LicenseRef-MITNC-1.0`, source-available; see `LICENSE`). Third-party dependencies remain under their respective licenses in `THIRD_PARTY_NOTICES.md`.

### Known Verification Boundaries
- Verified thoroughly across synthetic benchmarks (S0–S5), desktop/CLI/report consistency, 1280×720@125% zoom keyboard accessibility, and Chinese-path offline install/upgrade/uninstall tests.
- External real-world importer pilot (`D5-08`) and untrained new-user interactive timing trial (`D6-14`) remain open before declaring final GA.
