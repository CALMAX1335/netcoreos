# Manager UI smoke test (Windows PowerShell).
#
# Starts a real netcore-agent with the mock system adapter, launches the built
# NetCore OS Manager window with WebView2 remote debugging enabled, and drives
# the real React UI over the Chrome DevTools Protocol through
# manager-ui-driver.mjs: add a router, wait for the reachability probe, sign
# in, check the status and licence panels, switch to the dark theme, sign out,
# and remove the router. Screenshots are written to -OutDir.
#
# Usage (build the custom-protocol exe first):
#   cd manager
#   npm.cmd ci
#   npm.cmd run desktop:build -- --debug
#   cd ..
#   .\scripts\smoke-manager-ui.ps1 -ManagerExe D:\netcore-manager-target\debug\netcore-manager.exe
#
# The admin password is generated here, passed to the agent in the
# environment, and handed to the node driver as an argument. The agent data
# directory and the webview profile are removed afterwards; the manager's
# routers.json is removed if it did not exist before the run.

param(
    [string]$ManagerExe = "$PSScriptRoot\..\manager\src-tauri\target\debug\netcore-manager.exe",
    [string]$AgentExe = "$PSScriptRoot\..\backend\target\debug\netcore-agent.exe",
    [string]$NodeExe = "node",
    [int]$Port = 18085,
    [int]$DebugPort = 9223,
    [string]$OutDir = "$env:TEMP\netcore-manager-ui-smoke",
    [switch]$KeepData
)

$ErrorActionPreference = "Stop"

if (-not (Test-Path $ManagerExe)) {
    throw "manager binary not found: $ManagerExe (run: cd manager; npm.cmd run desktop:build -- --debug)"
}
if (-not (Test-Path $AgentExe)) {
    throw "agent binary not found: $AgentExe (run: cargo build -p netcore-agent)"
}
$ManagerExe = (Resolve-Path $ManagerExe).Path
$AgentExe = (Resolve-Path $AgentExe).Path
$node = (Get-Command $NodeExe -ErrorAction Stop).Source
$driver = Join-Path $PSScriptRoot "manager-ui-driver.mjs"

$dataDir = "$env:TEMP\netcore-manager-ui-smoke-data"
$roamingDir = Join-Path $env:APPDATA "os.netcore.manager"
$localDir = Join-Path $env:LOCALAPPDATA "os.netcore.manager"
$roamingExisted = Test-Path $roamingDir
$localExisted = Test-Path $localDir

if ((Test-Path $dataDir) -and -not $KeepData) { Remove-Item $dataDir -Recurse -Force }
New-Item -ItemType Directory -Path $dataDir -Force | Out-Null
if (Test-Path $OutDir) { Remove-Item $OutDir -Recurse -Force }
New-Item -ItemType Directory -Path $OutDir | Out-Null

$password = -join ((1..24) | ForEach-Object {
    "ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789"[(Get-Random -Maximum 56)]
})

$env:NETCORE_DEV = "1"
$env:NETCORE_BIND = "127.0.0.1:$Port"
$env:NETCORE_DATA_DIR = $dataDir
$env:NETCORE_DB = Join-Path $dataDir "netcore.db"
$env:NETCORE_TENANT = "manager-ui-smoke"
$env:NETCORE_ADMIN_PASSWORD = $password
$env:RUST_LOG = "warn"

$agentLog = Join-Path $OutDir "agent.log"
$agent = $null
$app = $null
$failed = $false

function Stop-OurWebviews {
    Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" -ErrorAction SilentlyContinue |
        Where-Object { $_.CommandLine -match 'os\.netcore\.manager' } |
        ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
}

try {
    $agent = Start-Process -FilePath $AgentExe -RedirectStandardOutput $agentLog -RedirectStandardError "$agentLog.err" -PassThru -NoNewWindow
    $health = $null
    for ($i = 0; $i -lt 80; $i++) {
        try {
            $h = Invoke-RestMethod -Uri "http://127.0.0.1:$Port/healthz" -TimeoutSec 2
            if ($h.status -eq "ok") { $health = $h; break }
        } catch { }
        Start-Sleep -Milliseconds 250
    }
    if (-not $health) { throw "agent did not answer /healthz on $Port" }
    "agent             ok  pid $($agent.Id) product=$($health.product) $($health.version)"

    $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = "--remote-debugging-port=$DebugPort"
    $app = Start-Process -FilePath $ManagerExe -PassThru
    "manager started   pid $($app.Id)"

    $ws = $null
    $deadline = (Get-Date).AddSeconds(240)
    while ((Get-Date) -lt $deadline) {
        Start-Sleep -Seconds 2
        $app.Refresh()
        if ($app.HasExited) { throw "manager exited early with code $($app.ExitCode)" }
        try {
            $list = (Invoke-WebRequest -Uri "http://127.0.0.1:$DebugPort/json/list" -UseBasicParsing -TimeoutSec 3).Content | ConvertFrom-Json
            $page = $list | Where-Object { $_.type -eq "page" -and $_.url -match 'tauri\.localhost' -and $_.webSocketDebuggerUrl } | Select-Object -First 1
            if ($page) { $ws = $page.webSocketDebuggerUrl; "webview page      $($page.url)"; break }
        } catch { }
    }
    if (-not $ws) { throw "webview page did not load in the manager window" }

    # Capture the driver through files: with ErrorActionPreference=Stop,
    # PowerShell 5.1 turns native stderr into a terminating error before the
    # exit code can be checked.
    $driverOut = Join-Path $OutDir "driver.out.log"
    $driverErr = Join-Path $OutDir "driver.err.log"
    $argLine = "`"$driver`" `"$ws`" $Port $password `"$OutDir`""
    $dp = Start-Process -FilePath $node -ArgumentList $argLine -NoNewWindow -PassThru -Wait -RedirectStandardOutput $driverOut -RedirectStandardError $driverErr
    if (Test-Path $driverOut) { Get-Content $driverOut | ForEach-Object { "driver: $_" } }
    if (Test-Path $driverErr) { Get-Content $driverErr | ForEach-Object { "driver! $_" } }
    if ($dp.ExitCode -ne 0) { throw "manager UI driver exited with $($dp.ExitCode)" }

    $routerFile = Join-Path $roamingDir "routers.json"
    if (Test-Path $routerFile) {
        "routers.json      " + ((Get-Content $routerFile -Raw).Trim() -replace '\s+', ' ')
    } else {
        "routers.json      missing at $routerFile"
    }
    "screenshots       $OutDir"
    "manager ui        ok  add, probe, sign in, status, licence, theme, sign out, remove"
}
catch {
    $failed = $true
    "SMOKE FAILED: $($_.Exception.Message)"
    if (Test-Path $agentLog) { "--- agent log"; Get-Content $agentLog -Tail 20 }
    if (Test-Path "$agentLog.err") { "--- agent stderr"; Get-Content "$agentLog.err" -Tail 20 }
}
finally {
    Remove-Item Env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS -ErrorAction SilentlyContinue
    if ($app -and -not $app.HasExited) { Stop-Process -Id $app.Id -Force -ErrorAction SilentlyContinue }
    if ($agent -and -not $agent.HasExited) { Stop-Process -Id $agent.Id -Force -ErrorAction SilentlyContinue }
    Start-Sleep -Seconds 2
    Stop-OurWebviews
    Get-ChildItem Env:NETCORE_* | ForEach-Object { Remove-Item "Env:$($_.Name)" -ErrorAction SilentlyContinue }
    Start-Sleep -Milliseconds 500
    if (-not $roamingExisted -and (Test-Path $roamingDir)) { Remove-Item $roamingDir -Recurse -Force -ErrorAction SilentlyContinue }
    if (-not $localExisted -and (Test-Path $localDir)) {
        Remove-Item $localDir -Recurse -Force -ErrorAction SilentlyContinue
        if (Test-Path $localDir) {
            Start-Sleep -Milliseconds 500
            Remove-Item $localDir -Recurse -Force -ErrorAction SilentlyContinue
        }
    }
    if (-not $KeepData) {
        if (Test-Path $dataDir) { Remove-Item $dataDir -Recurse -Force -ErrorAction SilentlyContinue }
    }
}

if ($failed) { exit 1 }
"smoke: all checks passed"
