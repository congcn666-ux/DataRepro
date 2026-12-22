# DataRepro 本地可重跑 CI。PowerShell 5.1。
# 用法：
#   powershell -NoProfile -File scripts/ci-local.ps1 -Scenario light
#   powershell -NoProfile -File scripts/ci-local.ps1 -Scenario full
#   powershell -NoProfile -File scripts/ci-local.ps1 -Scenario engine
param(
    [ValidateSet("light", "full", "engine")]
    [string]$Scenario = "full"
)

$ErrorActionPreference = "Stop"
$RepoRoot = Split-Path -Parent $PSScriptRoot
Set-Location $RepoRoot

$WorkRoot = Join-Path $env:TEMP ("datarepro-ci-" + [guid]::NewGuid().ToString("N"))
$ArtifactDir = Join-Path $WorkRoot "artifacts"
$UserDir = Join-Path $WorkRoot "user"
New-Item -ItemType Directory -Force -Path $ArtifactDir | Out-Null
New-Item -ItemType Directory -Force -Path $UserDir | Out-Null
$env:LOCALAPPDATA = $UserDir
$env:XDG_DATA_HOME = $UserDir
$env:DATAREPRO_CI_ARTIFACT_DIR = $ArtifactDir

function Invoke-Checked {
    param([string]$Label, [scriptblock]$Command)
    Write-Host "== $Label =="
    & $Command
    if ($LASTEXITCODE -ne 0) {
        throw "$Label 失败，退出码 $LASTEXITCODE"
    }
}

if ($env:GITHUB_OUTPUT) {
    "artifact_dir=$ArtifactDir" | Out-File -FilePath $env:GITHUB_OUTPUT -Encoding utf8 -Append
}

try {
    if ($Scenario -eq "light") {
        Invoke-Checked "fmt" { cargo fmt --all -- --check }
        Invoke-Checked "core tests" { cargo test --locked -p datarepro-core }
    }
    elseif ($Scenario -eq "engine") {
        Invoke-Checked "build cli" { cargo build --locked -p datarepro-cli --bins }
        Invoke-Checked "build sample adapters" { cargo build --locked -p datarepro-sample-adapter --bins }
        Invoke-Checked "engine scenarios" {
            cargo test --locked -p datarepro-cli --test d5_07_local_ci -- --nocapture
        }
    }
    else {
        Invoke-Checked "fmt" { cargo fmt --all -- --check }
        Invoke-Checked "clippy" { cargo clippy --workspace --all-targets --locked -- -D warnings }
        Invoke-Checked "full tests" { cargo test --locked }
    }

    $summary = @{
        scenario = $Scenario
        exit_code = 0
        artifacts = @(Get-ChildItem -Recurse -File $ArtifactDir | ForEach-Object { $_.FullName.Substring($ArtifactDir.Length).TrimStart("\", "/") })
    }
    $summaryPath = Join-Path $ArtifactDir "local-ci-summary.json"
    ($summary | ConvertTo-Json -Depth 5) | Set-Content -Encoding UTF8 $summaryPath
    Write-Host "CI 通过 scenario=$Scenario artifacts=$ArtifactDir"
    exit 0
}
catch {
    Write-Host $_
    exit 1
}
