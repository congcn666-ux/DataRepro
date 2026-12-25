# Windows x64 离线 NSIS 安装包构建与中文路径离线验收脚本（D6-15）
param(
    [switch]$SkipBuild,
    [switch]$SkipVerify
)

$ErrorActionPreference = 'Stop'
$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$DesktopDir = Join-Path $RepoRoot 'desktop'
$StageAdapters = Join-Path $DesktopDir 'artifacts/bundle-stage/adapters'
$ReleaseDir = Join-Path $DesktopDir 'artifacts/release'

function Invoke-Tool([string]$Program, [string[]]$Arguments) {
    & $Program @Arguments
    if ($LASTEXITCODE -ne 0) { throw "$Program $($Arguments -join ' ') failed ($LASTEXITCODE)" }
}

if (!$SkipBuild) {
Write-Host "== 1. 构建 Release 版独立 CLI 与内置 Rust 演示适配器 =="
Push-Location $RepoRoot
try {
    Invoke-Tool cargo @('build', '--release', '--locked', '-p', 'datarepro-cli', '-p', 'datarepro-sample-adapter', '--bins')
} finally {
    Pop-Location
}

New-Item -ItemType Directory -Force $StageAdapters | Out-Null
New-Item -ItemType Directory -Force $ReleaseDir | Out-Null

$AdapterBins = @(
    'datarepro-sample-adapter-a.exe',
    'datarepro-sample-adapter-b.exe',
    'datarepro-sample-adapter-c.exe',
    'datarepro-sample-adapter-new-error.exe',
    'datarepro-sample-adapter-empty.exe'
)
foreach ($bin in $AdapterBins) {
    $src = Join-Path $RepoRoot "target/release/$bin"
    if (!(Test-Path -LiteralPath $src)) { throw "缺少演示适配器二进制: $src" }
    Copy-Item -LiteralPath $src -Destination (Join-Path $StageAdapters $bin) -Force
}

$CliRelease = Join-Path $RepoRoot 'target/release/datarepro.exe'
$CliOut = Join-Path $ReleaseDir 'datarepro-cli-x64.exe'
Copy-Item -LiteralPath $CliRelease -Destination $CliOut -Force

Write-Host "== 2. 使用 Tauri Bundler 封装 Windows x64 NSIS 离线安装包（带 WebView2 offlineInstaller） =="
Push-Location $DesktopDir
try {
    Invoke-Tool npm.cmd @('run', 'tauri', '--', 'build', '--config', 'src-tauri/tauri.bundle.conf.json', '--', '--locked')
} finally {
    Pop-Location
}

$NsisDir = Join-Path $DesktopDir 'src-tauri/target/release/bundle/nsis'
$Installer = Get-ChildItem -LiteralPath $NsisDir -Filter '*setup.exe' | Sort-Object LastWriteTime -Descending | Select-Object -First 1
if (!$Installer) { throw "未在 $NsisDir 找到生成的 NSIS 安装包" }
$InstallerOut = Join-Path $ReleaseDir $Installer.Name
Copy-Item -LiteralPath $Installer.FullName -Destination $InstallerOut -Force

$InstallerHash = (Get-FileHash -LiteralPath $InstallerOut -Algorithm SHA256).Hash.ToLowerInvariant()
$CliHash = (Get-FileHash -LiteralPath $CliOut -Algorithm SHA256).Hash.ToLowerInvariant()

$Summary = [ordered]@{
    version = '0.1.0'
    arch = 'windows-x64'
    webview_mode = 'offlineInstaller'
    installer = [ordered]@{
        file_name = $Installer.Name
        size_bytes = (Get-Item -LiteralPath $InstallerOut).Length
        sha256 = "sha256:$InstallerHash"
    }
    cli = [ordered]@{
        file_name = (Split-Path -Leaf $CliOut)
        size_bytes = (Get-Item -LiteralPath $CliOut).Length
        sha256 = "sha256:$CliHash"
    }
    bundled_adapters = $AdapterBins
    generated_at_utc = (Get-Date).ToUniversalTime().ToString('o')
}
$SummaryPath = Join-Path $ReleaseDir 'package-summary.json'
$Summary | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath $SummaryPath -Encoding UTF8
Write-Host "安装包: $($Installer.Name) ($($Summary.installer.size_bytes) bytes) $($Summary.installer.sha256)"
Write-Host "独立CLI: datarepro-cli-x64.exe ($($Summary.cli.size_bytes) bytes) $($Summary.cli.sha256)"
} else {
    $AdapterBins = @(
        'datarepro-sample-adapter-a.exe',
        'datarepro-sample-adapter-b.exe',
        'datarepro-sample-adapter-c.exe',
        'datarepro-sample-adapter-new-error.exe',
        'datarepro-sample-adapter-empty.exe'
    )
    $CliOut = Join-Path $ReleaseDir 'datarepro-cli-x64.exe'
    $Installer = Get-ChildItem -LiteralPath $ReleaseDir -Filter '*setup.exe' | Sort-Object LastWriteTime -Descending | Select-Object -First 1
    if (!$Installer) { throw "未在 $ReleaseDir 找到已有 NSIS 安装包" }
    $InstallerOut = $Installer.FullName
}

if ($SkipVerify) { return }

Write-Host "== 3. 中文路径离线安装、桌面复跑、升级与卸载保数据验证 =="
$Sandbox = Join-Path $env:TEMP ("数据复现离线验收-" + [guid]::NewGuid().ToString('N').Substring(0, 8))
$InstallDir = Join-Path $Sandbox '安装目录\DataRepro'
$UserDataDir = Join-Path $Sandbox '用户工作数据'
$ProjectWorkDir = Join-Path $Sandbox '业务工作区\历史数据保留'
New-Item -ItemType Directory -Force $UserDataDir | Out-Null
New-Item -ItemType Directory -Force $ProjectWorkDir | Out-Null

$MarkerFile = Join-Path $ProjectWorkDir '工作数据标记.txt'
Set-Content -LiteralPath $MarkerFile -Value 'DO-NOT-DELETE-WORK-DATA' -Encoding UTF8

try {
    # 3.1 静默安装到中文路径
    $proc = Start-Process -FilePath $InstallerOut -ArgumentList @('/S', "/D=$InstallDir") -PassThru -Wait
    if ($proc.ExitCode -ne 0) { throw "NSIS 静默安装失败: $($proc.ExitCode)" }

    $InstalledExe = Join-Path $InstallDir 'datarepro-desktop.exe'
    $Uninstaller = Join-Path $InstallDir 'uninstall.exe'
    if (!(Test-Path -LiteralPath $InstalledExe)) { throw "安装后未找到主程序: $InstalledExe" }
    if (!(Test-Path -LiteralPath $Uninstaller)) { throw "安装后未找到卸载程序: $Uninstaller" }
    foreach ($check in @(
        'adapters/datarepro-sample-adapter-a.exe',
        'adapters/datarepro-sample-adapter-b.exe',
        'adapters/datarepro-sample-adapter-c.exe',
        'licenses/LICENSE-MIT',
        'licenses/LICENSE-APACHE',
        'licenses/THIRD_PARTY_NOTICES.md',
        'docs/04-contract.md'
    )) {
        $p = Join-Path $InstallDir $check
        if (!(Test-Path -LiteralPath $p)) { throw "安装包缺少预期文件: $check" }
    }
    Write-Host "中文路径安装与附带资源检查通过: $InstallDir"

    # 3.2 脱离开发工具 PATH，启动安装版桌面执行 S1 比对、约简与修复对照
    $EdgeDriver = Get-ChildItem (Join-Path $DesktopDir 'artifacts/webdriver') -Recurse -Filter 'msedgedriver.exe' |
        Sort-Object FullName -Descending | Select-Object -First 1
    if (!$EdgeDriver) { throw '缺少 msedgedriver.exe，请先运行一次 scripts/ci-desktop.ps1 下载匹配驱动' }
    Push-Location $DesktopDir
    try {
        $env:EDGE_DRIVER = $EdgeDriver.FullName
        $env:DATAREPRO_INSTALLED_APP = $InstalledExe
        $env:DATAREPRO_ISOLATED_LOCALAPPDATA = $UserDataDir
        Invoke-Tool node @('tests/d6-15-installed-smoke.mjs')
    } finally {
        Pop-Location
    }

    # 3.3 同路径静默覆盖升级，确认用户工作数据与安装版用户目录未删除
    $UserMarker = Join-Path $UserDataDir '用户数据留存验证.txt'
    Set-Content -LiteralPath $UserMarker -Value 'PRESERVE-ON-UPGRADE-AND-UNINSTALL' -Encoding UTF8
    $upProc = Start-Process -FilePath $InstallerOut -ArgumentList @('/S', "/D=$InstallDir") -PassThru -Wait
    if ($upProc.ExitCode -ne 0) { throw "NSIS 升级安装失败: $($upProc.ExitCode)" }
    if (!(Test-Path -LiteralPath $MarkerFile) -or !(Test-Path -LiteralPath $UserMarker)) {
        throw '升级重装后工作数据被意外删除'
    }
    Write-Host "同路径覆盖升级通过，工作数据与用户数据均完好留存"

    # 3.4 静默卸载，确认程序已卸载且工作数据完好保留
    $unProc = Start-Process -FilePath $Uninstaller -ArgumentList @('/S') -PassThru -Wait
    if ($unProc.ExitCode -ne 0) { throw "NSIS 静默卸载失败: $($unProc.ExitCode)" }
    for ($i = 0; $i -lt 30 -and (Test-Path -LiteralPath $InstalledExe); $i++) {
        Start-Sleep -Milliseconds 250
    }
    if (Test-Path -LiteralPath $InstalledExe) { throw '卸载后主程序仍残留' }
    if (!(Test-Path -LiteralPath $MarkerFile) -or !(Test-Path -LiteralPath $UserMarker)) {
        throw '卸载后工作数据或用户数据被意外删除'
    }
    Write-Host "静默卸载通过，安装主程序已移除且业务工作数据与用户数据均完整保留"

    # 3.5 另验独立 CLI：无开发工具 PATH、中文路径离线运行 S1 比对与脱敏报告
    $CliSandbox = Join-Path $Sandbox '独立命令行中文路径'
    New-Item -ItemType Directory -Force $CliSandbox | Out-Null
    $StandaloneCli = Join-Path $CliSandbox 'datarepro.exe'
    Copy-Item -LiteralPath $CliOut -Destination $StandaloneCli -Force
    foreach ($bin in $AdapterBins) {
        Copy-Item -LiteralPath (Join-Path $StageAdapters $bin) -Destination (Join-Path $CliSandbox $bin) -Force
    }
    Copy-Item -LiteralPath (Join-Path $RepoRoot 'tests/fixtures/synthetic/s1/s1_input.csv') -Destination (Join-Path $CliSandbox 's1_input.csv') -Force
    Set-Content -LiteralPath (Join-Path $CliSandbox 'seed.dat') -Value 'datarepro-offline-seed' -NoNewline -Encoding Ascii
    $Utf8NoBom = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText((Join-Path $CliSandbox 's1_contract.json'), @'
{
  "protocol": 1,
  "input_mapping": {"sku":"sku","product_name":"product_name","qty":"qty","unit_price":"unit_price","amount":"amount","updated_at":"updated_at"},
  "left_mapping": {"sku":"sku","product_name":"product_name","qty":"qty","unit_price":"unit_price","amount":"amount","updated_at":"updated_at"},
  "right_mapping": {"sku":"sku","product_name":"product_name","qty":"qty","unit_price":"unit_price","amount":"amount","updated_at":"updated_at"},
  "fields": [
    {"canonical_name":"sku","field_type":"text"},
    {"canonical_name":"product_name","field_type":"text"},
    {"canonical_name":"qty","field_type":"integer"},
    {"canonical_name":"unit_price","field_type":"decimal","decimal":{"scale":2,"rounding":"half_up"}},
    {"canonical_name":"amount","field_type":"decimal","decimal":{"scale":2,"rounding":"half_up"}},
    {"canonical_name":"updated_at","field_type":"text"}
  ],
  "business_keys": ["sku"],
  "ignored_fields": [{"field":"updated_at","reason":"S1 同步时间戳允许忽略"}],
  "allowed_changes": []
}
'@, $Utf8NoBom)

    $OldPath = $env:PATH
    $OldLocal = $env:LOCALAPPDATA
    try {
        $env:PATH = "$env:SystemRoot\System32;$env:SystemRoot\System32\Wbem;$env:SystemRoot\System32\WindowsPowerShell\v1.0"
        $env:LOCALAPPDATA = Join-Path $CliSandbox '用户目录'
        New-Item -ItemType Directory -Force $env:LOCALAPPDATA | Out-Null

        $verJson = & $StandaloneCli version --json
        if ($LASTEXITCODE -ne 0) { throw "独立 CLI version 失败: $LASTEXITCODE" }
        $cliPrj = Join-Path $CliSandbox '项目目录'
        & $StandaloneCli project init --dir $cliPrj --name '离线S1项目' --mode dual --json | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "独立 CLI project init 失败" }

        $leftRef = Join-Path $CliSandbox 'left.json'
        $rightRef = Join-Path $CliSandbox 'right.json'
        $regA = (& $StandaloneCli adapter register --alias offline-a --executable (Join-Path $CliSandbox 'datarepro-sample-adapter-a.exe') --build-id 'datarepro-sample-adapter-a@0.1.0' --format csv --supports-reset --supports-trace --json) | ConvertFrom-Json
        if ($LASTEXITCODE -ne 0) { throw "独立 CLI register A 失败" }
        $refA = if ($regA.data.reference) { $regA.data.reference } else { $regA.data }
        [System.IO.File]::WriteAllText($leftRef, ([ordered]@{ alias = $refA.alias; revision = [int]$refA.revision; fingerprint = $refA.fingerprint } | ConvertTo-Json), $Utf8NoBom)

        $regB = (& $StandaloneCli adapter register --alias offline-b --executable (Join-Path $CliSandbox 'datarepro-sample-adapter-b.exe') --build-id 'datarepro-sample-adapter-b@0.1.0' --format csv --supports-reset --supports-trace --json) | ConvertFrom-Json
        if ($LASTEXITCODE -ne 0) { throw "独立 CLI register B 失败" }
        $refB = if ($regB.data.reference) { $regB.data.reference } else { $regB.data }
        [System.IO.File]::WriteAllText($rightRef, ([ordered]@{ alias = $refB.alias; revision = [int]$refB.revision; fingerprint = $refB.fingerprint } | ConvertTo-Json), $Utf8NoBom)

        $cmpRaw = & $StandaloneCli compare --project $cliPrj --input (Join-Path $CliSandbox 's1_input.csv') --seed (Join-Path $CliSandbox 'seed.dat') --left-adapter $leftRef --right-adapter $rightRef --contract (Join-Path $CliSandbox 's1_contract.json') --json
        if ($LASTEXITCODE -ne 1) { throw "独立 CLI S1 compare 预期退出码 1，实际 $LASTEXITCODE" }
        $cmp = $cmpRaw | ConvertFrom-Json
        $runId = $cmp.data.manifest.run_id

        $repDir = Join-Path $CliSandbox '离线报告'
        & $StandaloneCli report --project $cliPrj --run-id $runId --out-dir $repDir --name 's1' --format both --json | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "独立 CLI report 失败" }
        $repText = Get-Content -LiteralPath (Join-Path $repDir 's1.json') -Raw -Encoding UTF8
        if ($repText.Contains('00123') -or $repText.Contains(':\')) {
            throw '独立 CLI 离线报告出现敏感原值或路径泄露'
        }
        Write-Host "独立 CLI 中文路径无开发工具 PATH 离线 S1 比对与脱敏报告验证通过 (run_id=$runId)"
    } finally {
        $env:PATH = $OldPath
        $env:LOCALAPPDATA = $OldLocal
    }

    Write-Host "D6_15_ALL_VERIFIED"
} finally {
    if (Test-Path -LiteralPath $Sandbox) {
        Remove-Item -LiteralPath $Sandbox -Recurse -Force -ErrorAction SilentlyContinue
    }
}
