# NetCore Central on PostgreSQL — phase 2 gate (Windows PowerShell).
#
# Phase 2 covers authentication and user management only. Platform, billing
# and licensing routes answer 501 on this backend until phases 3-4 land, and
# this script proves that boundary instead of hiding it.
#
# Creates a throwaway PostgreSQL cluster with the official binaries (the same
# ones test-postgres-rls.ps1 uses), applies the schema and bootstrap, starts
# netcore-central with NETCORE_CENTRAL_DATABASE_URL, and drives the auth/user
# HTTP surface. The cluster and data directory are removed on exit.
#
# Usage:
#   powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts/smoke-central-pg.ps1 `
#     -CentralExe D:\netcore-target\debug\netcore-central.exe

param(
    [string]$CentralExe = "$PSScriptRoot\..\target\debug\netcore-central.exe",
    [string]$PgBin = "$env:TEMP\netcore-pg\pgsql\bin",
    [string]$DataDir = "$env:TEMP\netcore-central-pg-smoke",
    [string]$PgRoot = "$env:TEMP\netcore-pg\smoke-cluster",
    [int]$Port = 19095,
    [int]$PgPort = 55433,
    [switch]$KeepData
)

$ErrorActionPreference = "Stop"

if (-not (Test-Path $CentralExe)) {
    throw "central binary not found: $CentralExe (run: cargo build -p netcore-central)"
}
$CentralExe = (Resolve-Path $CentralExe).Path

$initdb = Join-Path $PgBin "initdb.exe"
$pgctl = Join-Path $PgBin "pg_ctl.exe"
$psql = Join-Path $PgBin "psql.exe"
$createdb = Join-Path $PgBin "createdb.exe"
$isready = Join-Path $PgBin "pg_isready.exe"
foreach ($exe in @($initdb, $pgctl, $psql, $createdb, $isready)) {
    if (-not (Test-Path $exe)) { throw "PostgreSQL binary not found: $exe" }
}

$repo = Split-Path -Parent $PSScriptRoot
$migration = Join-Path $repo "database\migrations\central\0001_init.postgres.sql"
$bootstrap = Join-Path $repo "database\tests\postgres_bootstrap.sql"
foreach ($file in @($migration, $bootstrap)) {
    if (-not (Test-Path $file)) { throw "SQL file not found: $file" }
}

if (Test-Path $DataDir) { Remove-Item $DataDir -Recurse -Force }
if (Test-Path $PgRoot) { Remove-Item $PgRoot -Recurse -Force }
New-Item -ItemType Directory -Path $DataDir | Out-Null

$pgUser = "netcore_platform"
$pgPassword = "pg-smoke-2026"
$pgDb = "netcore_central"
$dsn = "postgres://${pgUser}:${pgPassword}@127.0.0.1:$PgPort/$pgDb"
$ownerPassword = "Central-Pg-Owner-2026"
$bizPassword = "Central-Pg-Biz-2026"
$bizPassword2 = "Central-Pg-Biz-New-2026"
$bizPassword3 = "Central-Pg-Biz-Newer-2026"
# 32 bytes of 0x22, hex. Smoke signing key only; never a production key.
$signingKey = ("22" * 32)

$pgStarted = $false
$proc = $null
$initdbLog = Join-Path $DataDir "initdb.log"
$pgLog = Join-Path $PgRoot "server.log"
$centralLog = Join-Path $DataDir "central.log"

function Invoke-Native {
    param([string]$Exe, [string[]]$Arguments)
    $ErrorActionPreference = "Continue"
    $out = & $Exe @Arguments 2>&1 | Out-String
    return [pscustomobject]@{ Code = $LASTEXITCODE; Output = $out }
}

# `pg_ctl start` is different: the postmaster inherits the pipe and keeps it
# open, so a captured call would wait for EOF forever. It runs through
# System.Diagnostics.Process with no redirection and is judged by exit code.
function Invoke-PgCtl {
    param([string[]]$Arguments)
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $pgctl
    $psi.Arguments = ($Arguments | ForEach-Object {
        if ($_ -match '[\s"]') { '"' + $_ + '"' } else { $_ }
    }) -join ' '
    $psi.UseShellExecute = $false
    $proc = [System.Diagnostics.Process]::Start($psi)
    $proc.WaitForExit()
    return $proc.ExitCode
}

function Wait-Pg {
    for ($i = 0; $i -lt 80; $i++) {
        & $isready -h 127.0.0.1 -p $PgPort 2>$null | Out-Null
        if ($LASTEXITCODE -eq 0) { return }
        Start-Sleep -Milliseconds 250
    }
    throw "postgres did not accept connections on $PgPort; see $pgLog"
}

function Wait-Health {
    for ($i = 0; $i -lt 80; $i++) {
        try {
            $h = Invoke-RestMethod -Uri "http://127.0.0.1:$Port/healthz" -TimeoutSec 2
            if ($h.status -eq "ok") { return $h }
        } catch { }
        Start-Sleep -Milliseconds 250
    }
    throw "central did not answer /healthz; see $centralLog and $centralLog.err"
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

function Get-HttpCode {
    param([scriptblock]$Call)
    try {
        & $Call | Out-Null
        return 200
    } catch {
        if ($_.Exception.Response) { return [int]$_.Exception.Response.StatusCode }
        throw
    }
}

function Expect-Status {
    param([scriptblock]$Call, [int]$Status, [string]$Label)
    $code = Get-HttpCode $Call
    if ($code -ne $Status) {
        throw "$Label expected HTTP $Status, got $code"
    }
    $Label + "  ok  HTTP $Status"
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
    $r = Invoke-Native $initdb @("-D", $PgRoot, "-U", "postgres", "-A", "trust", "-E", "UTF8", "--no-sync")
    if ($r.Code -ne 0) { throw "initdb failed (exit $($r.Code)):`n$($r.Output)" }
    Add-Content -Path (Join-Path $PgRoot "postgresql.conf") -Value "`n# netcore smoke harness`nport = $PgPort`nlisten_addresses = '127.0.0.1'`n"

    $code = Invoke-PgCtl @("-D", $PgRoot, "-l", $pgLog, "-w", "start")
    if ($code -ne 0) { throw "pg_ctl start failed (exit $code); see $pgLog" }
    $pgStarted = $true
    Wait-Pg

    $r = Invoke-Native $createdb @("-h", "127.0.0.1", "-p", "$PgPort", "-U", "postgres", $pgDb)
    if ($r.Code -ne 0) { throw "createdb failed (exit $($r.Code)):`n$($r.Output)" }
    $r = Invoke-Native $psql @("-h", "127.0.0.1", "-p", "$PgPort", "-U", "postgres", "-d", $pgDb, "-v", "ON_ERROR_STOP=1", "-q", "-f", $migration)
    if ($r.Code -ne 0) { throw "schema apply failed (exit $($r.Code)):`n$($r.Output)" }
    $r = Invoke-Native $psql @("-h", "127.0.0.1", "-p", "$PgPort", "-U", "postgres", "-d", $pgDb, "-v", "ON_ERROR_STOP=1", "-q", "-f", $bootstrap)
    if ($r.Code -ne 0) { throw "bootstrap failed (exit $($r.Code)):`n$($r.Output)" }

    # The service connects as the platform role, which bypasses RLS for the
    # authentication lookup. The schema is applied here by the administrator
    # role; the service is started with NETCORE_CENTRAL_MIGRATE=0 so it does
    # not attempt DDL with a runtime account.
    $grant = "ALTER ROLE $pgUser LOGIN PASSWORD '$pgPassword'; " +
             "ALTER ROLE netcore_app LOGIN PASSWORD 'pg-smoke-app-2026';"
    $r = Invoke-Native $psql @("-h", "127.0.0.1", "-p", "$PgPort", "-U", "postgres", "-d", $pgDb, "-v", "ON_ERROR_STOP=1", "-q", "-c", $grant)
    if ($r.Code -ne 0) { throw "service role setup failed (exit $($r.Code)):`n$($r.Output)" }

    $bizA = "biz-" + [guid]::NewGuid().ToString()
    $bizB = "biz-" + [guid]::NewGuid().ToString()
    $seed = "INSERT INTO businesses (id, name, business_type, country, contact_person, email, phone) VALUES " +
            "('$bizA', 'PG Smoke ISP A', 'isp', 'KE', 'Alice', 'alice@example.test', '254700000001'), " +
            "('$bizB', 'PG Smoke ISP B', 'isp', 'KE', 'Bob', 'bob@example.test', '254700000002');"
    $r = Invoke-Native $psql @("-h", "127.0.0.1", "-p", "$PgPort", "-U", "postgres", "-d", $pgDb, "-v", "ON_ERROR_STOP=1", "-q", "-c", $seed)
    if ($r.Code -ne 0) { throw "business seed failed (exit $($r.Code)):`n$($r.Output)" }

    $env:NETCORE_DEV = "1"
    $env:NETCORE_BIND = "127.0.0.1:$Port"
    $env:NETCORE_DATA_DIR = $DataDir
    $env:NETCORE_CENTRAL_ADMIN_PASSWORD = $ownerPassword
    $env:NETCORE_CENTRAL_DATABASE_URL = $dsn
    $env:NETCORE_CENTRAL_MIGRATE = "0"
    $env:NETCORE_LICENSE_SIGNING_KEY = $signingKey
    $env:RUST_LOG = "warn"

    $proc = Start-Process -FilePath $CentralExe -RedirectStandardOutput $centralLog -RedirectStandardError "$centralLog.err" -PassThru -NoNewWindow

    $health = Wait-Health
    if ($health.database -ne "postgres") {
        throw "healthz reports database='$($health.database)', expected postgres"
    }
    "healthz                 ok  database=postgres"

    $boundary = Error-Code { Call-Api GET "/dashboard" $null $null }
    Expect-Status { Call-Api GET "/dashboard" $null $null } 501 "unported route"
    if ($boundary -ne "backend_not_ported") {
        throw "501 boundary returned error code '$boundary', expected backend_not_ported"
    }

    Expect-Status { Call-Api POST "/auth/login" @{ username = "owner"; password = "wrong-password" } } 401 "wrong password"

    $login = Call-Api POST "/auth/login" @{ username = "owner"; password = $ownerPassword }
    if (-not $login.token) { throw "owner login returned no token" }
    $owner = $login.token
    if ($login.user.role -ne "platform_owner") { throw "owner role is '$($login.user.role)'" }
    "login (platform owner)  ok  role=platform_owner"

    $me = Call-Api GET "/auth/me" $null $owner
    if ($me.scope -ne "platform") { throw "owner scope is '$($me.scope)', expected platform" }
    if ($null -ne $me.business) { throw "platform owner me returned a business block" }
    "me (platform)           ok  scope=platform"

    $userA = Call-Api POST "/users" @{
        username = "pg-owner-a"; password = $bizPassword
        role = "business_owner"; business_id = $bizA
    } $owner
    $userB = Call-Api POST "/users" @{
        username = "pg-owner-b"; password = $bizPassword
        role = "business_owner"; business_id = $bizB
    } $owner
    "users created           ok  A=$($userA.id) B=$($userB.id)"

    $loginA = Call-Api POST "/auth/login" @{ username = "pg-owner-a"; password = $bizPassword }
    $tokenA = $loginA.token
    if ($loginA.user.role -ne "business_owner") { throw "business login role is '$($loginA.user.role)'" }
    $meA = Call-Api GET "/auth/me" $null $tokenA
    if ($meA.scope -ne "business" -or $meA.business.name -ne "PG Smoke ISP A") {
        throw "business me returned scope='$($meA.scope)' name='$($meA.business.name)'"
    }
    "business login          ok  scope=business name=PG Smoke ISP A"

    $listA = Call-Api GET "/users" $null $tokenA
    if ($listA.users.Count -ne 1 -or $listA.users[0].id -ne $userA.id) {
        throw "business A sees $($listA.users.Count) users, expected only its own"
    }
    "user list scoping       ok  one row, own business only"

    Expect-Status { Call-Api PATCH "/users/$($userB.id)" @{ active = $false } $tokenA } 404 "cross-tenant user patch"

    $null = Call-Api PATCH "/users/$($userA.id)" @{ active = $false } $owner
    Expect-Status { Call-Api GET "/auth/me" $null $tokenA } 401 "revoked session after deactivation"
    Expect-Status { Call-Api POST "/auth/login" @{ username = "pg-owner-a"; password = $bizPassword } } 401 "login while deactivated"

    $null = Call-Api PATCH "/users/$($userA.id)" @{ active = $true; password = $bizPassword2 } $owner
    $loginA2 = Call-Api POST "/auth/login" @{ username = "pg-owner-a"; password = $bizPassword2 }
    $tokenA2 = $loginA2.token
    if (-not $tokenA2) { throw "login with the owner-reset password failed" }
    "reactivation            ok  new password accepted"

    $null = Call-Api POST "/auth/password" @{
        current_password = $bizPassword2; new_password = $bizPassword3
    } $tokenA2
    Expect-Status { Call-Api POST "/auth/login" @{ username = "pg-owner-a"; password = $bizPassword2 } } 401 "stale password after change"
    $loginA3 = Call-Api POST "/auth/login" @{ username = "pg-owner-a"; password = $bizPassword3 }
    if (-not $loginA3.token) { throw "login with the changed password failed" }
    "password change         ok  old password refused"

    $null = Call-Api POST "/auth/logout" $null $loginA3.token
    Expect-Status { Call-Api GET "/auth/me" $null $loginA3.token } 401 "session revoked by logout"

    $auditSql = "SELECT COUNT(*) FROM audit_log WHERE action IN ('user.created','user.updated','auth.password_changed')"
    $r = Invoke-Native $psql @("-h", "127.0.0.1", "-p", "$PgPort", "-U", "postgres", "-d", $pgDb, "-t", "-A", "-c", $auditSql)
    if ($r.Code -ne 0) { throw "audit query failed (exit $($r.Code)):`n$($r.Output)" }
    $auditCount = $r.Output.Trim()
    if ([int]$auditCount -lt 5) {
        throw "audit_log has $auditCount user/password rows, expected at least 5"
    }
    "audit log               ok  $auditCount control-plane rows in postgres"
}
catch {
    $failed = $true
    "SMOKE FAILED: $($_.Exception.Message)"
    if (Test-Path $centralLog) { "--- central log"; Get-Content $centralLog -Tail 25 }
    if (Test-Path "$centralLog.err") { "--- central stderr"; Get-Content "$centralLog.err" -Tail 25 }
    if (Test-Path $pgLog) { "--- postgres log"; Get-Content $pgLog -Tail 25 }
}
finally {
    if ($proc -and -not $proc.HasExited) {
        Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue
        $proc.WaitForExit(5000) | Out-Null
    }
    if ($pgStarted) {
        $null = Invoke-PgCtl @("-D", $PgRoot, "-m", "immediate", "stop")
    }
    Get-ChildItem Env:NETCORE_* | ForEach-Object { Remove-Item "Env:$($_.Name)" -ErrorAction SilentlyContinue }
    if (-not $KeepData) {
        if (Test-Path $DataDir) { Remove-Item $DataDir -Recurse -Force -ErrorAction SilentlyContinue }
        if (Test-Path $PgRoot) { Remove-Item $PgRoot -Recurse -Force -ErrorAction SilentlyContinue }
    }
}

if ($failed) { exit 1 }
"smoke: all checks passed"