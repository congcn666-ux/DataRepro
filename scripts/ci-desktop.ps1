# Windows x64, run from a clean checkout with an interactive desktop.
$ErrorActionPreference = 'Stop'
Push-Location (Join-Path $PSScriptRoot '../desktop')
function Invoke-DesktopTool([string]$Program, [string[]]$Arguments) {
    & $Program @Arguments
    if ($LASTEXITCODE -ne 0) { throw "$Program failed ($LASTEXITCODE)" }
}
try {
    $runtime = Get-ChildItem "${env:ProgramFiles(x86)}\Microsoft\EdgeWebView\Application\*\msedgewebview2.exe" |
        Sort-Object { [version]$_.VersionInfo.ProductVersion } -Descending | Select-Object -First 1
    if (!$runtime) { throw 'WebView2 Runtime required' }
    if ($env:GITHUB_ACTIONS -ne 'true') {
        $version = ([version]$runtime.VersionInfo.ProductVersion).ToString()
        $root = Join-Path $PWD "artifacts/webdriver/$version"
        $driver = Join-Path $root 'msedgedriver.exe'
        if (!(Test-Path -LiteralPath $driver)) {
            New-Item -ItemType Directory -Force $root | Out-Null
            Invoke-WebRequest -UseBasicParsing "https://msedgedriver.microsoft.com/$version/edgedriver_win64.zip" -OutFile "$root/driver.zip"
            Expand-Archive "$root/driver.zip" -DestinationPath $root -Force
        }
        $signature = Get-AuthenticodeSignature -FilePath $driver
        if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Subject -notmatch 'CN=Microsoft Corporation,') {
            throw 'Unexpected Edge WebDriver signature'
        }
        Invoke-DesktopTool $driver @('--version')
        Invoke-DesktopTool cargo @('install', 'tauri-driver', '--locked', '--version', '2.2.0', '--root', 'artifacts/driver-tools')
    }
    Invoke-DesktopTool npm.cmd @('ci', '--ignore-scripts', '--no-audit', '--no-fund')
    Invoke-DesktopTool npm.cmd @('test')
    Push-Location (Join-Path $PSScriptRoot '..')
    try {
        Invoke-DesktopTool cargo @('build', '--locked', '-p', 'datarepro-cli', '-p', 'datarepro-sample-adapter', '--bins')
    } finally {
        Pop-Location
    }
    Invoke-DesktopTool cargo @('fmt', '--manifest-path', 'src-tauri/Cargo.toml', '--', '--check')
    Invoke-DesktopTool cargo @('test', '--manifest-path', 'src-tauri/Cargo.toml', '--locked')
    if ($env:GITHUB_ACTIONS -eq 'true') {
        $env:VITE_IPC_SMOKE = 'true'
        Invoke-DesktopTool npm.cmd @('run', 'tauri', '--', 'build', '--debug', '--no-bundle', '--features', 'smoke', '--', '--locked')
        Invoke-DesktopTool node @('tests/native-smoke.mjs')
        return
    }
    Invoke-DesktopTool npm.cmd @('run', 'tauri', '--', 'build', '--debug', '--no-bundle', '--', '--locked')
    $env:EDGE_DRIVER = $driver
    Invoke-DesktopTool npm.cmd @('run', 'smoke')
} finally {
    Pop-Location
}
