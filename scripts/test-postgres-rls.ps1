# NetCore Central — PostgreSQL schema and RLS test.
#
# Creates a throwaway cluster with the official PostgreSQL binaries, applies
# every migration under database/migrations/central, bootstraps the roles,
# then runs the RLS assertion suite. The suite rolls itself back; the cluster is deleted at the
# end unless -KeepData is set.
#
# This proves the database layer only. netcore-central serves its whole API
# on PostgreSQL since phase 7; see DEVELOPMENT-STATUS.md.
#
# Usage:
#   powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts/test-postgres-rls.ps1 `
#     -PgBin C:\path\to\pgsql\bin

param(
    [string]$PgBin = "$env:TEMP\netcore-pg\pgsql\bin",
    [int]$Port = 55432,
    [string]$Root = "$env:TEMP\netcore-pg\cluster",
    [switch]$KeepData
)

$ErrorActionPreference = "Stop"

$initdb = Join-Path $PgBin "initdb.exe"
$pgctl = Join-Path $PgBin "pg_ctl.exe"
$psql = Join-Path $PgBin "psql.exe"
$createdb = Join-Path $PgBin "createdb.exe"
foreach ($exe in @($initdb, $pgctl, $psql, $createdb)) {
    if (-not (Test-Path $exe)) { throw "PostgreSQL binary not found: $exe" }
}

$repo = Split-Path -Parent $PSScriptRoot
$migrations = @(Get-ChildItem (Join-Path $repo "database\migrations\central") -Filter "*.postgres.sql" |
    Sort-Object Name | ForEach-Object { $_.FullName })
if ($migrations.Count -eq 0) { throw "no Central migrations found" }
$bootstrap = Join-Path $repo "database\tests\postgres_bootstrap.sql"
$suite = Join-Path $repo "database\tests\postgres_rls.sql"
foreach ($f in @($migrations) + @($bootstrap, $suite)) {
    if (-not (Test-Path $f)) { throw "SQL file not found: $f" }
}

if (Get-NetTCPConnection -LocalPort $Port -State Listen -ErrorAction SilentlyContinue) {
    throw "port $Port is already in use"
}

if (Test-Path $Root) { Remove-Item $Root -Recurse -Force }
New-Item -ItemType Directory -Path $Root | Out-Null

# Short-lived tools are captured through a pipe: they exit and close it.
# `pg_ctl start` is different — the postmaster inherits the pipe and keeps it
# open, so a captured call would wait for EOF forever. It runs through
# System.Diagnostics.Process with no redirection and is judged by exit code.
function Invoke-Native {
    param([string]$Exe, [string[]]$Arguments)
    $ErrorActionPreference = "Continue"
    $out = & $Exe @Arguments 2>&1 | Out-String
    return [pscustomobject]@{ Code = $LASTEXITCODE; Output = $out }
}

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

$env:PGCLIENTENCODING = "UTF8"
$started = $false
$failed = $false

try {
    $r = Invoke-Native $initdb @("-D", $Root, "-U", "postgres", "-A", "trust", "-E", "UTF8", "--no-locale")
    if ($r.Code -ne 0) { throw "initdb failed (exit $($r.Code)):`n$($r.Output)" }
    "initdb                 ok  $Root"

    # The port lives in the config so pg_ctl needs no -o quoting.
    Add-Content -Path (Join-Path $Root "postgresql.conf") -Value "`n# netcore test harness`nport = $Port`nlisten_addresses = '127.0.0.1'`n"
    "configured             ok  port $Port, loopback only"

    $code = Invoke-PgCtl @("-D", $Root, "-l", (Join-Path $Root "server.log"), "-w", "start")
    if ($code -ne 0) { throw "pg_ctl start failed (exit $code); see $(Join-Path $Root 'server.log')" }
    $started = $true
    "postgres started       ok  port $Port"

    $r = Invoke-Native $createdb @("-h", "127.0.0.1", "-p", "$Port", "-U", "postgres", "netcore_test")
    if ($r.Code -ne 0) { throw "createdb failed (exit $($r.Code)):`n$($r.Output)" }
    "database created       ok  netcore_test"

    foreach ($migration in $migrations) {
        $r = Invoke-Native $psql @("-h", "127.0.0.1", "-p", "$Port", "-U", "postgres",
            "-d", "netcore_test", "-v", "ON_ERROR_STOP=1", "-q", "-f", $migration)
        if ($r.Code -ne 0) { throw "schema migration failed on $(Split-Path -Leaf $migration) (exit $($r.Code)):`n$($r.Output)" }
        "schema applied         ok  $(Split-Path -Leaf $migration)"
    }

    $r = Invoke-Native $psql @("-h", "127.0.0.1", "-p", "$Port", "-U", "postgres",
        "-d", "netcore_test", "-v", "ON_ERROR_STOP=1", "-q", "-f", $bootstrap)
    if ($r.Code -ne 0) { throw "role bootstrap failed (exit $($r.Code)):`n$($r.Output)" }
    "roles and grants       ok  netcore_app, netcore_platform, netcore_auth (definer)"

    $r = Invoke-Native $psql @("-h", "127.0.0.1", "-p", "$Port", "-U", "postgres",
        "-d", "netcore_test", "-v", "ON_ERROR_STOP=1", "-q", "-f", $suite)
    if ($r.Code -ne 0) { throw "RLS suite failed (exit $($r.Code)):`n$($r.Output)" }
    if ($r.Output.Trim()) { $r.Output.Trim() }
    "RLS suite              ok  scoped reads, blocked writes, per-tenant idempotency, composite FKs, definer auth"
}
catch {
    $failed = $true
    "POSTGRES TEST FAILED: $($_.Exception.Message)"
}
finally {
    if ($started) {
        $code = Invoke-PgCtl @("-D", $Root, "-m", "fast", "-w", "stop")
        if ($code -eq 0) { "postgres stopped       ok" } else { "postgres stop exit $code" }
    }
    if (-not $KeepData) {
        Start-Sleep -Milliseconds 500
        Remove-Item $Root -Recurse -Force -ErrorAction SilentlyContinue
    }
    Remove-Item Env:PGCLIENTENCODING -ErrorAction SilentlyContinue
}

if ($failed) { exit 1 }
"postgres: all checks passed"
