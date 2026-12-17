# NetCore Central - PostgreSQL TLS and connection-pool test.
#
# Creates a throwaway PostgreSQL cluster with TLS (a private CA and server
# certificate made with openssl), applies every migration under
# database/migrations/central, bootstraps the roles, then starts
# netcore-central in production mode (NETCORE_DEV unset) to prove:
#
#   - verified TLS is required and negotiated for every pooled connection
#   - an unknown CA, a missing CA file and a URL without sslmode=require fail startup
#   - the platform pool and the tenant pool each open a second connection
#     under concurrent load (they are pools, not one connection per role)
#   - NETCORE_CENTRAL_APP_DATABASE_URL signs the tenant pool in as netcore_app
#     directly, without SET ROLE
#   - pool size and timeout settings are validated
#
# Usage:
#   powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts/test-central-tls-pool.ps1 `
#     -CentralExe D:\netcore-target\debug\netcore-central.exe `
#     -OpenSsl "C:\Program Files\Git\usr\bin\openssl.exe"
#
# -OpenSsl defaults to openssl.exe on PATH or Git for Windows' copy.

param(
    [string]$CentralExe = "$PSScriptRoot\..\target\debug\netcore-central.exe",
    [string]$PgBin = "$env:TEMP\netcore-pg\pgsql\bin",
    [string]$OpenSsl = "",
    [int]$Port = 19097,
    [int]$AppPort = 19098,
    [int]$PgPort = 55441,
    [string]$Root = "$env:TEMP\netcore-central-tls-pool",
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
foreach ($exe in @($initdb, $pgctl, $psql, $createdb)) {
    if (-not (Test-Path $exe)) { throw "PostgreSQL binary not found: $exe" }
}

if (-not $OpenSsl) {
    $found = Get-Command "openssl.exe" -ErrorAction SilentlyContinue
    if ($found) {
        $OpenSsl = $found.Source
    } elseif (Test-Path "$env:ProgramFiles\Git\usr\bin\openssl.exe") {
        $OpenSsl = "$env:ProgramFiles\Git\usr\bin\openssl.exe"
    } else {
        throw "openssl not found; pass -OpenSsl <path to openssl.exe>"
    }
}
if (-not (Test-Path $OpenSsl)) { throw "openssl not found: $OpenSsl" }

$repo = Split-Path -Parent $PSScriptRoot
$migrations = @(Get-ChildItem (Join-Path $repo "database\migrations\central") -Filter "*.postgres.sql" |
    Sort-Object Name | ForEach-Object { $_.FullName })
if ($migrations.Count -eq 0) { throw "no Central migrations found" }
$bootstrap = Join-Path $repo "database\tests\postgres_bootstrap.sql"
foreach ($file in @($migrations) + @($bootstrap)) {
    if (-not (Test-Path $file)) { throw "SQL file not found: $file" }
}

foreach ($p in @($Port, $AppPort, $PgPort)) {
    if (Get-NetTCPConnection -LocalPort $p -State Listen -ErrorAction SilentlyContinue) {
        throw "port $p is already in use"
    }
}

$data = Join-Path $Root "data"
$certs = Join-Path $Root "certs"
$caCrt = Join-Path $certs "ca.crt"
$db = "netcore_tls"
$pgPassword = "pg-tls-2026"
$appPassword = "pg-tls-app-2026"
$ownerPassword = "tls-owner-pass-2026"
$tlsUrl = "postgres://netcore_platform:${pgPassword}@127.0.0.1:$PgPort/${db}?sslmode=require"
$plainUrl = "postgres://netcore_platform:${pgPassword}@127.0.0.1:$PgPort/$db"
$appUrl = "postgres://netcore_app:${appPassword}@127.0.0.1:$PgPort/${db}?sslmode=require"
$appPlainUrl = "postgres://netcore_app:${appPassword}@127.0.0.1:$PgPort/$db"

if (Test-Path $Root) { Remove-Item $Root -Recurse -Force }
New-Item -ItemType Directory -Path $certs -Force | Out-Null

$env:PGCLIENTENCODING = "UTF8"
$pgStarted = $false
$central = $null
$failures = New-Object System.Collections.Generic.List[string]
$http = $null
$script:lastFailLine = ""

function Invoke-Native {
    param([string]$Exe, [string[]]$Arguments)
    $ErrorActionPreference = "Continue"
    $out = & $Exe @Arguments 2>&1 | Out-String
    return [pscustomobject]@{ Code = $LASTEXITCODE; Output = $out }
}

# `pg_ctl start` hands the postmaster our pipe; run it without redirection and
# judge it by exit code.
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

function Invoke-Sql {
    param([string]$Query, [string]$Database = $db)
    $r = Invoke-Native $psql @("-h", "127.0.0.1", "-p", "$PgPort", "-U", "postgres", "-d", $Database,
        "-t", "-A", "-v", "ON_ERROR_STOP=1", "-c", $Query)
    if ($r.Code -ne 0) { throw "psql failed: $($r.Output.Trim())" }
    return $r.Output.Trim()
}

function Check {
    param([string]$Name, [bool]$Ok, [string]$Detail)
    if ($Ok) {
        "  ok   {0,-52} {1}" -f $Name, $Detail
    } else {
        $failures.Add($Name)
        "  FAIL {0,-52} {1}" -f $Name, $Detail
    }
}

function Set-CentralEnv {
    param(
        [int]$OnPort,
        [string]$Url,
        [string]$AppUrl,
        [string]$CaFile,
        [string]$PoolSize,
        [string]$PoolTimeout
    )
    Get-ChildItem Env:NETCORE_* -ErrorAction SilentlyContinue | ForEach-Object {
        Remove-Item "Env:$($_.Name)" -ErrorAction SilentlyContinue
    }
    # NETCORE_DEV is deliberately unset: production rules apply.
    $env:NETCORE_BIND = "127.0.0.1:$OnPort"
    $env:NETCORE_TOKEN_SECRET = "0123456789abcdef0123456789abcdef"
    $env:NETCORE_CENTRAL_DATABASE_URL = $Url
    if ($AppUrl) { $env:NETCORE_CENTRAL_APP_DATABASE_URL = $AppUrl }
    if ($CaFile) { $env:NETCORE_CENTRAL_DATABASE_CA = $CaFile }
    $env:NETCORE_CENTRAL_MIGRATE = "0"
    $env:NETCORE_CENTRAL_ADMIN_PASSWORD = $ownerPassword
    $env:NETCORE_CENTRAL_DB_POOL_SIZE = $PoolSize
    $env:NETCORE_CENTRAL_DB_POOL_TIMEOUT = $PoolTimeout
    $env:RUST_LOG = "warn"
}

function Start-Central {
    param([string]$Tag)
    $out = Join-Path $Root "$Tag.out.log"
    $err = Join-Path $Root "$Tag.err.log"
    $proc = Start-Process -FilePath $CentralExe -RedirectStandardOutput $out -RedirectStandardError $err -PassThru -WindowStyle Hidden
    return [pscustomobject]@{ Proc = $proc; Out = $out; Err = $err }
}

function Wait-Healthy {
    param([int]$OnPort, $Instance)
    for ($i = 0; $i -lt 60; $i++) {
        Start-Sleep -Milliseconds 300
        if ($Instance.Proc.HasExited) { return $false }
        try {
            $h = Invoke-RestMethod -Uri "http://127.0.0.1:$OnPort/healthz" -TimeoutSec 2
            if ($h.database -eq "postgres") { return $true }
        } catch { }
    }
    return $false
}

function Stop-Central {
    param($Instance)
    if ($Instance -and $Instance.Proc -and -not $Instance.Proc.HasExited) {
        Stop-Process -Id $Instance.Proc.Id -Force -ErrorAction SilentlyContinue
        $Instance.Proc.WaitForExit(5000) | Out-Null
    }
    # Wait for the server to notice the closed sockets before the next phase counts connections.
    for ($i = 0; $i -lt 40; $i++) {
        $n = [int](Invoke-Sql "SELECT count(*) FROM pg_stat_activity WHERE datname = '$db' AND usename IN ('netcore_platform', 'netcore_app')")
        if ($n -eq 0) { break }
        Start-Sleep -Milliseconds 150
    }
}

# Start the binary once and expect it to refuse to start. Returns the exit
# code and combined logs; a process still alive after 20s is killed.
function Invoke-CentralOnce {
    param([string]$Tag)
    $inst = Start-Central $Tag
    # Cache the handle while the process runs; without it ExitCode is empty
    # after the process has exited.
    $null = $inst.Proc.Handle
    if (-not $inst.Proc.WaitForExit(20000)) {
        Stop-Process -Id $inst.Proc.Id -Force -ErrorAction SilentlyContinue
        return [pscustomobject]@{ Code = -1; Text = "still running after 20s" }
    }
    $text = (((Get-Content $inst.Out -ErrorAction SilentlyContinue) -join "`n") + "`n" +
             ((Get-Content $inst.Err -ErrorAction SilentlyContinue) -join "`n")) -replace '\x1b\[[0-9;]*m', ''
    return [pscustomobject]@{ Code = $inst.Proc.ExitCode; Text = $text }
}

function Get-FailureLine {
    param([string]$Text)
    $line = $Text -split "`n" | Where-Object { $_ -match 'failed to start' } | Select-Object -First 1
    if (-not $line) { $line = ($Text -split "`n" | Where-Object { $_.Trim() } | Select-Object -Last 1) }
    if (-not $line) { return "(no output)" }
    $i = $line.IndexOf("error=")
    if ($i -ge 0) { $line = $line.Substring($i) }
    $line = $line.Trim()
    if ($line.Length -gt 150) { $line = $line.Substring(0, 150) }
    return $line
}

function Initialize-Http {
    Add-Type -AssemblyName System.Net.Http
    $script:http = New-Object System.Net.Http.HttpClient
    $script:http.Timeout = [TimeSpan]::FromSeconds(30)
}

function Send-Request {
    param([string]$Method, [string]$Path, [int]$OnPort, [string]$Token, $Body)
    $m = [System.Net.Http.HttpMethod]::Get
    if ($Method -eq "POST") { $m = [System.Net.Http.HttpMethod]::Post }
    $req = [System.Net.Http.HttpRequestMessage]::new($m, "http://127.0.0.1:$OnPort$Path")
    if ($Token) {
        $req.Headers.Authorization = [System.Net.Http.Headers.AuthenticationHeaderValue]::new("Bearer", $Token)
    }
    if ($null -ne $Body) {
        $json = $Body | ConvertTo-Json -Compress
        $req.Content = [System.Net.Http.StringContent]::new($json, [System.Text.Encoding]::UTF8, "application/json")
    }
    return $script:http.SendAsync($req)
}

function Read-Response {
    param($Task)
    $resp = $Task.GetAwaiter().GetResult()
    $body = $resp.Content.ReadAsStringAsync().GetAwaiter().GetResult()
    $json = $null
    try { $json = $body | ConvertFrom-Json } catch { }
    return [pscustomobject]@{ Status = [int]$resp.StatusCode; Body = $body; Json = $json }
}

function Invoke-Call {
    param([string]$Method, [string]$Path, [int]$OnPort, [string]$Token, $Body)
    return Read-Response (Send-Request -Method $Method -Path $Path -OnPort $OnPort -Token $Token -Body $Body)
}

# Open a psql session that holds an ACCESS EXCLUSIVE lock on one table for a
# few seconds. The table's readers block on it, which lets the test hold
# pooled connections busy and watch the pool open more of them.
function Start-TableLock {
    param([string]$Table, [int]$Seconds)
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $psql
    $psi.Arguments = "-h 127.0.0.1 -p $PgPort -U postgres -w -d $db -v ON_ERROR_STOP=1 " +
        "-c `"BEGIN; LOCK TABLE $Table IN ACCESS EXCLUSIVE MODE; SELECT pg_sleep($Seconds); COMMIT;`""
    $psi.UseShellExecute = $false
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $proc = [System.Diagnostics.Process]::Start($psi)
    for ($i = 0; $i -lt 50; $i++) {
        Start-Sleep -Milliseconds 100
        $held = [int](Invoke-Sql "SELECT count(*) FROM pg_locks l JOIN pg_class c ON c.oid = l.relation JOIN pg_database d ON d.oid = l.database WHERE d.datname = '$db' AND c.relname = '$Table' AND l.mode = 'AccessExclusiveLock' AND l.granted")
        if ($held -ge 1) { return $proc }
    }
    if (-not $proc.HasExited) { $proc.Kill() }
    throw "table lock on $Table was not acquired"
}

# Poll until at least $Expected sessions sit blocked on a lock.
function Wait-LockWaiters {
    param([int]$Expected, [int]$TimeoutMs = 4000)
    $deadline = (Get-Date).AddMilliseconds($TimeoutMs)
    $n = 0
    do {
        $n = [int](Invoke-Sql "SELECT count(*) FROM pg_stat_activity WHERE datname = '$db' AND wait_event_type = 'Lock'")
        if ($n -ge $Expected) { break }
        Start-Sleep -Milliseconds 100
    } while ((Get-Date) -lt $deadline)
    return $n
}

function Get-ConnectionCount {
    return [int](Invoke-Sql "SELECT count(*) FROM pg_stat_activity WHERE datname = '$db' AND usename IN ('netcore_platform', 'netcore_app')")
}

function Get-SslSummary {
    return Invoke-Sql "SELECT count(*) FILTER (WHERE s.ssl)::text || '/' || count(*)::text || ' ' || COALESCE(min(s.version), '-') FROM pg_stat_activity a JOIN pg_stat_ssl s USING (pid) WHERE a.datname = '$db' AND a.usename IN ('netcore_platform', 'netcore_app')"
}

try {
    "== certificates"
    $r = Invoke-Native $OpenSsl @("version")
    if ($r.Code -ne 0) { throw "openssl failed: $($r.Output.Trim())" }
    "  $($r.Output.Trim())"

    $caKey = Join-Path $certs "ca.key"
    $srvKey = Join-Path $certs "server.key"
    $srvCsr = Join-Path $certs "server.csr"
    $srvCrt = Join-Path $certs "server.crt"
    $ext = Join-Path $certs "server.ext"
    Set-Content -Path $ext -Encoding Ascii -Value @(
        "basicConstraints=CA:FALSE",
        "keyUsage=digitalSignature,keyEncipherment",
        "extendedKeyUsage=serverAuth",
        "subjectAltName=DNS:localhost,IP:127.0.0.1"
    )
    $r = Invoke-Native $OpenSsl @("req", "-x509", "-newkey", "rsa:2048", "-nodes", "-keyout", $caKey, "-out", $caCrt,
        "-days", "2", "-subj", "/CN=NetCore Central Test CA",
        "-addext", "basicConstraints=critical,CA:TRUE", "-addext", "keyUsage=critical,keyCertSign,cRLSign")
    if ($r.Code -ne 0) { throw "CA generation failed: $($r.Output.Trim())" }
    $r = Invoke-Native $OpenSsl @("req", "-newkey", "rsa:2048", "-nodes", "-keyout", $srvKey, "-out", $srvCsr,
        "-subj", "/CN=localhost")
    if ($r.Code -ne 0) { throw "server key generation failed: $($r.Output.Trim())" }
    $r = Invoke-Native $OpenSsl @("x509", "-req", "-in", $srvCsr, "-CA", $caCrt, "-CAkey", $caKey,
        "-CAcreateserial", "-out", $srvCrt, "-days", "2", "-extfile", $ext)
    if ($r.Code -ne 0) { throw "server certificate signing failed: $($r.Output.Trim())" }
    "  private CA and localhost/127.0.0.1 server certificate generated"

    "== postgres cluster"
    $r = Invoke-Native $initdb @("-D", $data, "-U", "postgres", "-A", "trust", "-E", "UTF8", "--no-locale")
    if ($r.Code -ne 0) { throw "initdb failed: $($r.Output.Trim())" }
    $confRoot = $Root.Replace("\", "/")
    Add-Content -Path (Join-Path $data "postgresql.conf") -Value @(
        "",
        "# netcore tls/pool test harness",
        "port = $PgPort",
        "listen_addresses = '127.0.0.1'",
        "ssl = on",
        "ssl_cert_file = '$confRoot/certs/server.crt'",
        "ssl_key_file = '$confRoot/certs/server.key'"
    )
    $code = Invoke-PgCtl @("-D", $data, "-l", (Join-Path $Root "server.log"), "-w", "start")
    if ($code -ne 0) { throw "pg_ctl start failed (exit $code); see $(Join-Path $Root 'server.log')" }
    $pgStarted = $true
    $sslOn = Invoke-Sql "SHOW ssl" "postgres"
    Check "postgres ssl=on" ($sslOn -eq "on") "SHOW ssl -> $sslOn"

    $r = Invoke-Native $createdb @("-h", "127.0.0.1", "-p", "$PgPort", "-U", "postgres", $db)
    if ($r.Code -ne 0) { throw "createdb failed: $($r.Output.Trim())" }
    foreach ($migration in $migrations) {
        $r = Invoke-Native $psql @("-h", "127.0.0.1", "-p", "$PgPort", "-U", "postgres", "-d", $db,
            "-v", "ON_ERROR_STOP=1", "-q", "-f", $migration)
        if ($r.Code -ne 0) { throw "migration failed on $(Split-Path -Leaf $migration): $($r.Output.Trim())" }
    }
    $r = Invoke-Native $psql @("-h", "127.0.0.1", "-p", "$PgPort", "-U", "postgres", "-d", $db,
        "-v", "ON_ERROR_STOP=1", "-q", "-f", $bootstrap)
    if ($r.Code -ne 0) { throw "bootstrap failed: $($r.Output.Trim())" }
    $grant = "ALTER ROLE netcore_platform LOGIN PASSWORD '$pgPassword'; " +
             "ALTER ROLE netcore_app LOGIN PASSWORD '$appPassword';"
    $r = Invoke-Native $psql @("-h", "127.0.0.1", "-p", "$PgPort", "-U", "postgres", "-d", $db,
        "-v", "ON_ERROR_STOP=1", "-q", "-c", $grant)
    if ($r.Code -ne 0) { throw "role login setup failed: $($r.Output.Trim())" }
    "  schema, bootstrap and service logins ready"

    Initialize-Http

    "== production mode, verified TLS"
    Set-CentralEnv -OnPort $Port -Url $tlsUrl -CaFile $caCrt -PoolSize "2" -PoolTimeout "10"
    $central = Start-Central "prod"
    $healthy = Wait-Healthy $Port $central
    Check "starts with NETCORE_DEV unset, sslmode=require, CA file" $healthy "healthz database=postgres"
    if (-not $healthy) {
        Get-Content $central.Out -ErrorAction SilentlyContinue | Select-Object -Last 15
        Get-Content $central.Err -ErrorAction SilentlyContinue | Select-Object -Last 15
        throw "central did not become healthy in production mode"
    }

    $sslSummary = Get-SslSummary
    $conns = Get-ConnectionCount
    Check "pooled connections negotiate TLS" ($sslSummary -match '^2/2 TLSv') "pg_stat_ssl $sslSummary"
    Check "one connection per pool after startup" ($conns -eq 2) "connections=$conns (pool size 2 per role)"

    $login = Invoke-Call "POST" "/api/v1/auth/login" $Port "" @{ username = "owner"; password = $ownerPassword }
    Check "owner login over TLS through definer functions" ($login.Status -eq 200 -and [bool]$login.Json.token) "status=$($login.Status), token length=$($login.Json.token.Length)"
    $token = $login.Json.token
    $me = Invoke-Call "GET" "/api/v1/auth/me" $Port $token $null
    Check "session resolves through the pooled tenant connection" ($me.Status -eq 200 -and $me.Json.user.username -eq "owner" -and $me.Json.scope -eq "platform") "me.user.username=$($me.Json.user.username) scope=$($me.Json.scope)"

    "== pool growth under concurrency"
    $lock = Start-TableLock "sessions" 6
    $t1 = Send-Request -Method "GET" -Path "/api/v1/auth/me" -OnPort $Port -Token $token -Body $null
    $t2 = Send-Request -Method "GET" -Path "/api/v1/auth/me" -OnPort $Port -Token $token -Body $null
    $waiting = Wait-LockWaiters 2
    $conns = Get-ConnectionCount
    Check "tenant pool opens a second connection under load" ($waiting -eq 2 -and $conns -eq 3) "waiting=$waiting connections=$conns (1 platform + 2 tenant)"
    $r1 = Read-Response $t1
    $r2 = Read-Response $t2
    $null = $lock.WaitForExit(15000)
    Check "both blocked tenant requests complete after the lock" ($r1.Status -eq 200 -and $r2.Status -eq 200 -and $r1.Json.user.username -eq "owner" -and $r2.Json.user.username -eq "owner") "status=$($r1.Status),$($r2.Status)"

    $lock = Start-TableLock "businesses" 6
    $t1 = Send-Request -Method "GET" -Path "/api/v1/dashboard" -OnPort $Port -Token $token -Body $null
    $t2 = Send-Request -Method "GET" -Path "/api/v1/dashboard" -OnPort $Port -Token $token -Body $null
    $waiting = Wait-LockWaiters 2
    $conns = Get-ConnectionCount
    Check "platform pool opens a second connection under load" ($waiting -eq 2 -and $conns -eq 4) "waiting=$waiting connections=$conns (2 platform + 2 tenant)"
    $r1 = Read-Response $t1
    $r2 = Read-Response $t2
    $null = $lock.WaitForExit(15000)
    Check "both blocked platform requests complete after the lock" ($r1.Status -eq 200 -and $r2.Status -eq 200 -and $null -ne $r1.Json.businesses -and $null -ne $r2.Json.businesses) "status=$($r1.Status),$($r2.Status)"

    $sslSummary = Get-SslSummary
    Check "every pooled connection negotiates TLS" ($sslSummary -match '^4/4 TLSv') "pg_stat_ssl $sslSummary"

    Stop-Central $central
    $central = $null

    "== startup refusals (NETCORE_DEV unset)"
    Set-CentralEnv -OnPort 19099 -Url $tlsUrl -CaFile $caCrt -PoolSize "2" -PoolTimeout "10"
    Remove-Item Env:NETCORE_CENTRAL_DATABASE_CA -ErrorAction SilentlyContinue
    $r = Invoke-CentralOnce "no-ca"
    Check "unknown CA is refused" ($r.Code -eq 1 -and $r.Text -match 'failed to start' -and $r.Text -match 'UnknownIssuer') "exit=$($r.Code)"
    "    -> $(Get-FailureLine $r.Text)"

    Set-CentralEnv -OnPort 19099 -Url $plainUrl -CaFile $caCrt -PoolSize "2" -PoolTimeout "10"
    $r = Invoke-CentralOnce "plain-url"
    Check "refuses a database URL without sslmode=require" ($r.Code -eq 1 -and $r.Text -match 'NETCORE_CENTRAL_DATABASE_URL must set sslmode=require') "exit=$($r.Code)"
    "    -> $(Get-FailureLine $r.Text)"

    Set-CentralEnv -OnPort 19099 -Url $tlsUrl -AppUrl $appPlainUrl -CaFile $caCrt -PoolSize "2" -PoolTimeout "10"
    $r = Invoke-CentralOnce "app-plain-url"
    Check "refuses an app database URL without sslmode=require" ($r.Code -eq 1 -and $r.Text -match 'NETCORE_CENTRAL_APP_DATABASE_URL must set sslmode=require') "exit=$($r.Code)"
    "    -> $(Get-FailureLine $r.Text)"

    Set-CentralEnv -OnPort 19099 -Url $tlsUrl -CaFile (Join-Path $certs "missing-ca.crt") -PoolSize "2" -PoolTimeout "10"
    $r = Invoke-CentralOnce "missing-ca"
    Check "missing CA file fails with the file path" ($r.Code -eq 1 -and $r.Text -match 'NETCORE_CENTRAL_DATABASE_CA: cannot read') "exit=$($r.Code)"
    "    -> $(Get-FailureLine $r.Text)"

    Set-CentralEnv -OnPort 19099 -Url $tlsUrl -CaFile $caCrt -PoolSize "0" -PoolTimeout "10"
    $r = Invoke-CentralOnce "pool-size"
    Check "pool size 0 is rejected" ($r.Code -eq 1 -and $r.Text -match 'NETCORE_CENTRAL_DB_POOL_SIZE') "exit=$($r.Code)"
    "    -> $(Get-FailureLine $r.Text)"

    Set-CentralEnv -OnPort 19099 -Url $tlsUrl -CaFile $caCrt -PoolSize "2" -PoolTimeout "0"
    $r = Invoke-CentralOnce "pool-timeout"
    Check "pool timeout 0 is rejected" ($r.Code -eq 1 -and $r.Text -match 'NETCORE_CENTRAL_DB_POOL_TIMEOUT') "exit=$($r.Code)"
    "    -> $(Get-FailureLine $r.Text)"

    "== dedicated netcore_app login (NETCORE_CENTRAL_APP_DATABASE_URL)"
    Set-CentralEnv -OnPort $AppPort -Url $tlsUrl -AppUrl $appUrl -CaFile $caCrt -PoolSize "2" -PoolTimeout "10"
    $central = Start-Central "app-url"
    $healthy = Wait-Healthy $AppPort $central
    Check "starts with a netcore_app login for the tenant pool" $healthy "healthz database=postgres"
    if ($healthy) {
        $login = Invoke-Call "POST" "/api/v1/auth/login" $AppPort "" @{ username = "owner"; password = $ownerPassword }
        Check "owner login on the dedicated tenant login" ($login.Status -eq 200 -and [bool]$login.Json.token) "status=$($login.Status)"
        $me = Invoke-Call "GET" "/api/v1/auth/me" $AppPort $login.Json.token $null
        Check "session resolves without SET ROLE" ($me.Status -eq 200 -and $me.Json.user.username -eq "owner" -and $me.Json.scope -eq "platform") "me.user.username=$($me.Json.user.username) scope=$($me.Json.scope)"
        $loginRole = Invoke-Sql "SELECT count(*) FILTER (WHERE a.usename = 'netcore_app')::text || '/' || count(*)::text || ' ' || count(*) FILTER (WHERE s.ssl)::text FROM pg_stat_activity a JOIN pg_stat_ssl s USING (pid) WHERE a.datname = '$db' AND a.pid <> pg_backend_pid()"
        Check "tenant pool is signed in as netcore_app over TLS" ($loginRole -eq "1/2 2") "netcore_app/total connections, ssl count: $loginRole"
    } else {
        Get-Content $central.Out -ErrorAction SilentlyContinue | Select-Object -Last 15
        Get-Content $central.Err -ErrorAction SilentlyContinue | Select-Object -Last 15
    }
    Stop-Central $central
    $central = $null

    "== server without TLS"
    $code = Invoke-PgCtl @("-D", $data, "-m", "fast", "-w", "stop")
    if ($code -ne 0) { throw "postgres stop for the no-TLS check failed (exit $code)" }
    Add-Content -Path (Join-Path $data "postgresql.conf") -Value "`n# ssl disabled for the negative check`nssl = off`n"
    $code = Invoke-PgCtl @("-D", $data, "-l", (Join-Path $Root "server-2.log"), "-w", "start")
    if ($code -ne 0) { throw "postgres restart with ssl=off failed (exit $code)" }
    $sslOff = Invoke-Sql "SHOW ssl" "postgres"
    if ($sslOff -ne "off") { throw "could not disable ssl for the negative check (SHOW ssl -> $sslOff)" }
    Set-CentralEnv -OnPort 19099 -Url $tlsUrl -CaFile $caCrt -PoolSize "2" -PoolTimeout "10"
    $r = Invoke-CentralOnce "server-no-tls"
    Check "sslmode=require refuses a server without TLS" ($r.Code -eq 1 -and $r.Text -match 'failed to start' -and $r.Text -match 'server does not support TLS') "exit=$($r.Code)"
    "    -> $(Get-FailureLine $r.Text)"
}
catch {
    "TLS/POOL TEST ERROR: $($_.Exception.Message)"
    if ($central) {
        "--- central stdout"; Get-Content $central.Out -ErrorAction SilentlyContinue | Select-Object -Last 15
        "--- central stderr"; Get-Content $central.Err -ErrorAction SilentlyContinue | Select-Object -Last 15
    }
    $failures.Add("fatal error")
}
finally {
    if ($central -and $central.Proc -and -not $central.Proc.HasExited) {
        Stop-Process -Id $central.Proc.Id -Force -ErrorAction SilentlyContinue
    }
    if ($pgStarted) {
        $code = Invoke-PgCtl @("-D", $data, "-m", "fast", "-w", "stop")
        if ($code -ne 0) { "postgres stop exit $code" }
    }
    if ($http) { $http.Dispose() }
    Get-ChildItem Env:NETCORE_* -ErrorAction SilentlyContinue | ForEach-Object {
        Remove-Item "Env:$($_.Name)" -ErrorAction SilentlyContinue
    }
    Remove-Item Env:PGCLIENTENCODING -ErrorAction SilentlyContinue
    if (-not $KeepData) {
        Start-Sleep -Milliseconds 300
        Remove-Item $Root -Recurse -Force -ErrorAction SilentlyContinue
    }
}

if ($failures.Count -gt 0) {
    "FAILED: $($failures -join ', ')"
    exit 1
}
"central tls/pool: all checks passed"
