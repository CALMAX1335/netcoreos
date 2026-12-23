# Manager core smoke test (Windows PowerShell).
#
# Starts a real netcore-agent with the mock system adapter, then runs the
# manager's own HTTP client (netcore-manager-core, via the manager_probe
# example) through health, login, status, license, logout and a revoked-token
# check. Nothing in the client is mocked.
#
# Usage:
#   cargo build -p netcore-manager-core --example manager_probe
#   .\scripts\smoke-manager-core.ps1 -ProbeExe .\target\debug\examples\manager_probe.exe
#
# The admin password is generated here, passed to the agent in the
# environment and piped to the probe on stdin, so it never appears in a
# process command line. The data directory is removed afterwards unless
# -KeepData is set.

param(
    [string]$ProbeExe = "$PSScriptRoot\..\backend\target\debug\examples\manager_probe.exe",
    [string]$AgentExe = "$PSScriptRoot\..\backend\target\debug\netcore-agent.exe",
    [string]$DataDir = "$env:TEMP\netcore-manager-smoke",
    [int]$Port = 18084,
    [switch]$KeepData
)

$ErrorActionPreference = "Stop"

if (-not (Test-Path $AgentExe)) {
    throw "agent binary not found: $AgentExe (run: cargo build -p netcore-agent)"
}
if (-not (Test-Path $ProbeExe)) {
    throw "probe binary not found: $ProbeExe (run: cargo build -p netcore-manager-core --example manager_probe)"
}
$AgentExe = (Resolve-Path $AgentExe).Path
$ProbeExe = (Resolve-Path $ProbeExe).Path

if (Test-Path $DataDir) { Remove-Item $DataDir -Recurse -Force }
New-Item -ItemType Directory -Path $DataDir | Out-Null

$password = -join ((1..24) | ForEach-Object {
    "ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789"[(Get-Random -Maximum 56)]
})

$env:NETCORE_DEV = "1"
$env:NETCORE_BIND = "127.0.0.1:$Port"
$env:NETCORE_DATA_DIR = $DataDir
$env:NETCORE_DB = Join-Path $DataDir "netcore.db"
$env:NETCORE_TENANT = "manager-smoke"
$env:NETCORE_ADMIN_PASSWORD = $password
$env:RUST_LOG = "warn"

$log = Join-Path $DataDir "agent.log"
$proc = Start-Process -FilePath $AgentExe -RedirectStandardOutput $log -RedirectStandardError "$log.err" -PassThru -NoNewWindow

function Wait-Health {
    for ($i = 0; $i -lt 60; $i++) {
        try {
            $h = Invoke-RestMethod -Uri "http://127.0.0.1:$Port/healthz" -TimeoutSec 2
            if ($h.status -eq "ok") { return $h }
        } catch { }
        Start-Sleep -Milliseconds 250
    }
    throw "agent did not answer /healthz; see $log and $log.err"
}

$failed = $false
try {
    $health = Wait-Health
    "agent health       ok  product=$($health.product) version=$($health.version)"

    # The probe reports failures on stderr; with $ErrorActionPreference=Stop,
    # PowerShell 5.1 would turn that into a terminating error before the exit
    # code can be checked.
    $ErrorActionPreference = "Continue"
    $out = ($password | & $ProbeExe "http://127.0.0.1:$Port" "admin" 2>&1 | Out-String)
    $code = $LASTEXITCODE
    $ErrorActionPreference = "Stop"

    foreach ($line in ($out -split "`r?`n" | Where-Object { $_.Trim() })) {
        "probe: $line"
    }
    if ($code -ne 0) {
        throw "manager_probe exited with $code"
    }

    $required = @(
        "health ok product=NetCore OS",
        "login ok user=admin role=business_owner",
        "status ok edition=community adapter=mock",
        "license ok edition=community features=5 signature_verified=false commercial_valid=true",
        "logout ok",
        "revoked ok HTTP 401"
    )
    foreach ($needle in $required) {
        if ($out -notmatch [regex]::Escape($needle)) {
            throw "probe output did not contain '$needle'"
        }
    }
    "manager core       ok  health, login, status, license, logout, revoked-token refusal"
}
catch {
    $failed = $true
    "SMOKE FAILED: $($_.Exception.Message)"
    if (Test-Path $log) { "--- agent log"; Get-Content $log -Tail 20 }
    if (Test-Path "$log.err") { "--- agent stderr"; Get-Content "$log.err" -Tail 20 }
}
finally {
    if ($proc -and -not $proc.HasExited) {
        Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue
        $proc.WaitForExit(5000) | Out-Null
    }
    Get-ChildItem Env:NETCORE_* | ForEach-Object { Remove-Item "Env:$($_.Name)" -ErrorAction SilentlyContinue }
    if (-not $KeepData -and (Test-Path $DataDir)) { Remove-Item $DataDir -Recurse -Force -ErrorAction SilentlyContinue }
}

if ($failed) { exit 1 }
"smoke: all checks passed"
