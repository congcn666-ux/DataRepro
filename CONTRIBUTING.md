# Contributing to DataRepro

Thank you for your interest in contributing to **DataRepro**!

## Development Setup

- **Rust**: `1.80+` (`rustup component add rustfmt clippy`)
- **Node.js**: `20+` or `24+` with `npm`
- **OS**: Windows 10/11 x64 recommended for full Tauri desktop + WebView2 testing; core crates and CLI also build with standard Cargo toolchains.

## Running Tests Locally

```powershell
# Format, clippy, and core domain tests
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
powershell -NoProfile -File scripts/ci-local.ps1 -Scenario light

# Full engine & CLI integration suite
powershell -NoProfile -File scripts/ci-local.ps1 -Scenario full

# Desktop frontend unit tests & build
Push-Location desktop
npm ci
npm test
npm run build
Pop-Location

# Full desktop Rust + WebView2 smoke (background window mode)
$env:DATAREPRO_TEST_BACKGROUND = '1'
powershell -NoProfile -File scripts/ci-desktop.ps1
```

## Pull Request Guidelines

1. Keep changes focused and include tests for new behavior or bug fixes.
2. Never commit real customer data, private logs, credentials, local databases, or installer binaries (`.exe`, `.msi`). Use synthetic fixtures only.
3. Preserve strict honesty on verification labels (do not blur quick vs full passes or partial vs verified reductions).
4. Ensure formatting, Clippy (`-D warnings`), and relevant tests pass before submitting.

## License

By contributing, you agree that your contributions will be licensed under the **MIT + NO CLAUDE License (MITNC-1.0)** (source-available; see [LICENSE](LICENSE)).
