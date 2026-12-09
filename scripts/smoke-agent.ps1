# NetCore agent smoke test (Windows PowerShell).
#
# Starts the agent against a throwaway data directory with the mock system
# adapter, then exercises the real HTTP surface: health, login, session,
# interfaces, status and customers. Nothing is mocked in the client; if a
# request fails the script exits non-zero and prints the response.
#
# Usage:
#   .\scripts\smoke-agent.ps1 -AgentExe .\target\debug\netcore-agent.exe
#
# The admin password is generated here and passed in the environment, so the
# first-boot banner is not parsed. The data directory is deleted afterwards
# unless -KeepData is set.

param(
    [string]$AgentExe = "$PSScriptRoot\..\target\debug\netcore-agent.exe",
    [string]$DataDir = "$env:TEMP\netcore-smoke",
    [int]$Port = 18080,
    [switch]$KeepData
)

$ErrorActionPreference = "Stop"

if (-not (Test-Path $AgentExe)) {
    throw "agent binary not found: $AgentExe (run: cargo build -p netcore-agent)"
}
$AgentExe = (Resolve-Path $AgentExe).Path

if (Test-Path $DataDir) { Remove-Item $DataDir -Recurse -Force }
New-Item -ItemType Directory -Path $DataDir | Out-Null

$password = -join ((1..24) | ForEach-Object {
    "ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789"[(Get-Random -Maximum 56)]
})

$env:NETCORE_DEV = "1"
$env:NETCORE_BIND = "127.0.0.1:$Port"
$env:NETCORE_DATA_DIR = $DataDir
$env:NETCORE_DB = Join-Path $DataDir "netcore.db"
$env:NETCORE_TENANT = "smoke"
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

function Call-Api {
    param([string]$Method, [string]$Path, $Body, [string]$Token)
    $uri = "http://127.0.0.1:$Port/api/v1$Path"
    $headers = @{}
    if ($Token) { $headers["Authorization"] = "Bearer $Token" }
    $req = @{ Method = $Method; Uri = $uri; Headers = $headers; TimeoutSec = 15 }
    if ($null -ne $Body) {
        $req["ContentType"] = "application/json"
        $req["Body"] = ($Body | ConvertTo-Json -Depth 8)
    }
    Invoke-RestMethod @req
}

function Expect-Status {
    param([scriptblock]$Call, [int]$Status, [string]$Label)
    try {
        & $Call | Out-Null
        throw "$Label unexpectedly succeeded"
    } catch {
        $code = $null
        if ($_.Exception.Response) { $code = [int]$_.Exception.Response.StatusCode }
        if ($code -ne $Status) {
            throw "$Label expected HTTP $Status, got $code ($($_.Exception.Message))"
        }
        $Label + "  ok  HTTP $Status"
    }
}

function Error-Code {
    param([scriptblock]$Call)
    try { & $Call | Out-Null } catch {
        $text = $null
        if ($_.ErrorDetails -and $_.ErrorDetails.Message) {
            $text = $_.ErrorDetails.Message
        } elseif ($_.Exception.Response) {
            $stream = $_.Exception.Response.GetResponseStream()
            if ($stream) {
                $reader = New-Object System.IO.StreamReader($stream)
                $text = $reader.ReadToEnd()
            }
        }
        if (-not $text) { return $null }
        try { return ($text | ConvertFrom-Json).error.code } catch { return $text }
    }
    return $null
}

$failed = $false
try {
    $health = Wait-Health
    "healthz            ok  product=$($health.product) version=$($health.version)"

    Expect-Status { Call-Api POST "/auth/login" @{ username = "admin"; password = "wrong-password" } } 401 "wrong password"

    $login = Call-Api POST "/auth/login" @{ username = "admin"; password = $password }
    if (-not $login.token) { throw "login returned no token" }
    $token = $login.token
    "login              ok  role=$($login.user.role)"

    $me = Call-Api GET "/auth/me" $null $token
    "auth/me            ok  edition=$($me.edition) adapter=$($me.system)"
    if ($me.system -ne "mock") { throw "expected the mock adapter, got $($me.system)" }
    if ($me.edition -ne "community") { throw "unlicensed agent must report Community, got $($me.edition)" }

    $ifaces = Call-Api GET "/interfaces" $null $token
    "interfaces         ok  count=$($ifaces.interfaces.Count) adapter=$($ifaces.adapter)"

    $status = Call-Api GET "/system/status" $null $token
    "system/status      ok  customers=$($status.counts.customers) active_subscriptions=$($status.counts.active_subscriptions)"

    $customers = Call-Api GET "/billing/customers?limit=5" $null $token
    "billing/customers  ok  count=$($customers.customers.Count)"

    # Community edition: core network works (interfaces above), paid modules
    # are refused by the server, not merely hidden in the UI.
    $featureCode = Error-Code { Call-Api POST "/hotspot/users" @{
        username = "smoke-user"; password = "Smoke-Pass-2026"; package_id = "pkg-none"
    } $token }
    if ($featureCode -ne "feature_not_entitled") {
        throw "expected feature_not_entitled from a paid module, got '$featureCode'"
    }
    "paid module gate   ok  403 feature_not_entitled"

    $denied = $false
    try {
        Call-Api GET "/billing/expenses" $null $null | Out-Null
    } catch {
        $denied = $_.Exception.Response.StatusCode.value__ -eq 401
    }
    if (-not $denied) { throw "unauthenticated request was not rejected with 401" }
    "anonymous request  ok  rejected with 401"

    Call-Api POST "/auth/logout" $null $token | Out-Null
    Expect-Status { Call-Api GET "/auth/me" $null $token } 401 "revoked session"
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
