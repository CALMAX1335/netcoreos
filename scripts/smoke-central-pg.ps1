# NetCore Central on PostgreSQL — full gate (Windows PowerShell).
#
# Central runs only on PostgreSQL. This covers authentication and user
# management, the platform routes (businesses, routers, audit, support
# tickets, settings, dashboard), licensing plus billing (plans, licences,
# public key, invoices, manual payments, idempotency, overpayment, void), and
# the tenant path: a business session runs as netcore_app under row-level
# security, reads and pays only its own invoices, and is refused platform
# writes.
#
# Creates a throwaway PostgreSQL cluster with the official binaries (the same
# ones test-postgres-rls.ps1 uses), applies the schema and bootstrap, starts
# netcore-central with NETCORE_CENTRAL_DATABASE_URL, and drives the auth/user
# HTTP surface. The cluster and data directory are removed on exit.
#
# Usage:
#   powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts/smoke-central-pg.ps1 `
#     -CentralExe D:\netcore-target\debug\netcore-central.exe
#
# Browser gates (needs node + built binaries):
#   ... -Playwright -NodeBin C:\path\to\node -Paid `
#       -AgentExe D:\netcore-target\debug\netcore-agent.exe

param(
    [string]$CentralExe = "$PSScriptRoot\..\target\debug\netcore-central.exe",
    [string]$AgentExe = "",
    [string]$PgBin = "$env:TEMP\netcore-pg\pgsql\bin",
    [string]$DataDir = "$env:TEMP\netcore-central-pg-smoke",
    [string]$PgRoot = "$env:TEMP\netcore-pg\smoke-cluster",
    [int]$Port = 19095,
    [int]$PgPort = 55433,
    [string]$NodeBin = "",
    [switch]$Playwright,
    [switch]$Paid,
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
$migrations = @(Get-ChildItem (Join-Path $repo "database\migrations\central") -Filter "*.postgres.sql" |
    Sort-Object Name | ForEach-Object { $_.FullName })
if ($migrations.Count -eq 0) { throw "no Central migrations found" }
$bootstrap = Join-Path $repo "database\tests\postgres_bootstrap.sql"
foreach ($file in @($migrations) + @($bootstrap)) {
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

# npm and Vite write progress and teardown noise to stderr. Under this
# script's Stop preference, Windows PowerShell 5.1 turns a redirected native
# stderr line into a terminating error, so the exit code is the only judge.
function Invoke-Npm {
    param([string]$NodeDir, [string]$WorkDir, [string[]]$Arguments)
    Push-Location $WorkDir
    try {
        $ErrorActionPreference = "Continue"
        $out = & (Join-Path $NodeDir "npm.cmd") @Arguments 2>&1 | Out-String
        return [pscustomobject]@{ Code = $LASTEXITCODE; Output = $out }
    }
    finally {
        Pop-Location
    }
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
    try {
        Invoke-RestMethod @req
    } catch {
        $code = "no response"
        if ($_.Exception.Response) { $code = [int]$_.Exception.Response.StatusCode }
        $detail = $_.ErrorDetails.Message
        if (-not $detail) { $detail = $_.Exception.Message }
        throw "$Method $Path -> HTTP $code : $detail"
    }
}

function Get-HttpCode {
    param([scriptblock]$Call)
    try {
        & $Call | Out-Null
        return 200
    } catch {
        if ($_.Exception.Response) { return [int]$_.Exception.Response.StatusCode }
        if ($_.Exception.Message -match 'HTTP (\d{3})') { return [int]$Matches[1] }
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
        } elseif ($_.Exception.Message -match 'HTTP \d{3} : (.+)$') {
            $text = $Matches[1]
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
    foreach ($migration in $migrations) {
        $r = Invoke-Native $psql @("-h", "127.0.0.1", "-p", "$PgPort", "-U", "postgres", "-d", $pgDb, "-v", "ON_ERROR_STOP=1", "-q", "-f", $migration)
        if ($r.Code -ne 0) { throw "schema apply failed on $(Split-Path -Leaf $migration) (exit $($r.Code)):`n$($r.Output)" }
    }
    $r = Invoke-Native $psql @("-h", "127.0.0.1", "-p", "$PgPort", "-U", "postgres", "-d", $pgDb, "-v", "ON_ERROR_STOP=1", "-q", "-f", $bootstrap)
    if ($r.Code -ne 0) { throw "bootstrap failed (exit $($r.Code)):`n$($r.Output)" }

    # The service connects as the platform role, which bypasses RLS for
    # platform staff operations only; authentication runs as netcore_app
    # through the definer functions. The schema is applied here by the
    # administrator role; the service is started with NETCORE_CENTRAL_MIGRATE=0
    # so it does not attempt DDL with a runtime account.
    $grant = "ALTER ROLE $pgUser LOGIN PASSWORD '$pgPassword'; " +
             "ALTER ROLE netcore_app LOGIN PASSWORD 'pg-smoke-app-2026';"
    $r = Invoke-Native $psql @("-h", "127.0.0.1", "-p", "$PgPort", "-U", "postgres", "-d", $pgDb, "-v", "ON_ERROR_STOP=1", "-q", "-c", $grant)
    if ($r.Code -ne 0) { throw "service role setup failed (exit $($r.Code)):`n$($r.Output)" }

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

    # Every Central route is merged on this backend now; an unknown path is a
    # 404, not a 501 that would hide a typo.
    Expect-Status { Call-Api GET "/no-such-route" $null $null } 404 "unknown path"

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

    $bizA = Call-Api POST "/businesses" @{
        name = "PG Smoke ISP A"; business_type = "isp"; country = "KE"
        contact_person = "Alice"; email = "alice@example.test"; phone = "254700000001"
    } $owner
    $bizB = Call-Api POST "/businesses" @{
        name = "PG Smoke ISP B"; business_type = "isp"; country = "KE"
        contact_person = "Bob"; email = "bob@example.test"; phone = "254700000002"
    } $owner
    "businesses created      ok  A=$($bizA.id) B=$($bizB.id)"

    $userA = Call-Api POST "/users" @{
        username = "pg-owner-a"; password = $bizPassword
        role = "business_owner"; business_id = $bizA.id
    } $owner
    $userB = Call-Api POST "/users" @{
        username = "pg-owner-b"; password = $bizPassword
        role = "business_owner"; business_id = $bizB.id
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

    # Phase 5: business sessions run on the tenant connection as netcore_app,
    # with row-level security scoped to their business. The same SQL that
    # serves platform staff returns one row here, not every row.
    $scopeDash = Call-Api GET "/dashboard" $null $tokenA
    if ($scopeDash.scope -ne "business" -or $scopeDash.businesses -ne 1) {
        throw "business dashboard scope='$($scopeDash.scope)' businesses=$($scopeDash.businesses)"
    }
    $scopeBiz = Call-Api GET "/businesses" $null $tokenA
    if ($scopeBiz.businesses.Count -ne 1 -or $scopeBiz.businesses[0].id -ne $bizA.id) {
        throw "business A sees $($scopeBiz.businesses.Count) businesses, expected only its own"
    }
    "business scope          ok  dashboard and business list return one row"

    Expect-Status { Call-Api GET "/businesses/$($bizB.id)" $null $tokenA } 404 "cross-tenant business read"
    Expect-Status { Call-Api POST "/businesses" @{
        name = "Nope"; business_type = "isp"; country = "KE"
        contact_person = "No"; email = "no@example.test"; phone = "254700000009"
    } $tokenA } 403 "business creating a business"
    Expect-Status { Call-Api GET "/licenses" $null $tokenA } 403 "business licence list"
    $null = Call-Api GET "/settings" $null $tokenA
    Expect-Status { Call-Api PUT "/settings" @{ settings = @{ nope = "nope" } } $tokenA } 403 "business writing settings"
    "business refusals       ok  cross-tenant 404, platform writes 403"

    $listA = Call-Api GET "/users" $null $tokenA
    if ($listA.users.Count -ne 1 -or $listA.users[0].id -ne $userA.id) {
        throw "business A sees $($listA.users.Count) users, expected only its own"
    }
    "user list scoping       ok  one row, own business only"

    # A business owner creates a colleague. The request names business B; the
    # handler forces the caller's own business, and the insert runs as
    # netcore_app, so row-level security admits it only under A's scope.
    $staffA = Call-Api POST "/users" @{
        username = "pg-owner-a-staff"; password = $bizPassword
        role = "business_admin"; business_id = $bizB.id
    } $tokenA
    if ($staffA.business_id -ne $bizA.id) {
        throw "business-created user landed in '$($staffA.business_id)', expected its own business"
    }
    "business user create    ok  business_id forced to the caller's tenant"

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

    # Platform surface on PostgreSQL.
    $bizList = Call-Api GET "/businesses?search=PG%20Smoke" $null $owner
    if ($bizList.businesses.Count -ne 2) {
        throw "business search returned $($bizList.businesses.Count) rows, expected 2"
    }
    "business list           ok  search matched 2"

    $detail = Call-Api GET "/businesses/$($bizA.id)" $null $owner
    if ($detail.business.name -ne "PG Smoke ISP A") {
        throw "business detail returned '$($detail.business.name)'"
    }
    if ($null -ne $detail.license) { throw "a fresh business reported a licence" }
    if ($detail.subscriptions.Count -ne 0) { throw "a fresh business has subscriptions" }
    "business detail         ok  no invented licence or subscription"

    $null = Call-Api PATCH "/businesses/$($bizA.id)" @{ name = "PG Smoke ISP A Renamed" } $owner
    $renamed = Call-Api GET "/businesses/$($bizA.id)" $null $owner
    if ($renamed.business.name -ne "PG Smoke ISP A Renamed") {
        throw "business patch did not persist"
    }
    "business update         ok  patch and read back"

    $null = Call-Api POST "/businesses/$($bizA.id)/status" @{ status = "suspended"; note = "smoke" } $owner
    $suspended = Call-Api GET "/businesses/$($bizA.id)" $null $owner
    if ($suspended.business.status -ne "suspended") { throw "business status did not change" }
    $null = Call-Api POST "/businesses/$($bizA.id)/status" @{ status = "active"; note = "smoke" } $owner
    "business status         ok  suspend then activate"

    $routers = Call-Api GET "/routers" $null $owner
    if ($routers.routers.Count -ne 0) { throw "routers reported $($routers.routers.Count) rows" }
    "routers                 ok  empty on a fresh database"

    $ticket = Call-Api POST "/support/tickets" @{
        business_id = $bizA.id; subject = "PG ticket"; body = "Router down since 08:10"
    } $owner
    $ticketDetail = Call-Api GET "/support/tickets/$($ticket.id)" $null $owner
    if ($ticketDetail.ticket.body -ne "Router down since 08:10") {
        throw "ticket detail did not return the body"
    }
    $null = Call-Api PATCH "/support/tickets/$($ticket.id)" @{ status = "resolved" } $owner
    "support ticket          ok  body read, status resolved"

    $null = Call-Api PUT "/settings" @{ settings = @{ smoke_key = "smoke-value" } } $owner
    $stored = Call-Api GET "/settings" $null $owner
    $smokeSetting = $stored.settings | Where-Object { $_.key -eq "smoke_key" }
    if ($smokeSetting.value -ne "smoke-value") { throw "settings round-trip lost the value" }
    "settings                ok  round-trip"

    # Licensing and billing on PostgreSQL.
    $plan = Call-Api POST "/plans" @{
        name = "PG Professional Monthly"; edition = "professional"
        price_monthly_cents = 250000; price_quarterly_cents = 700000; price_annual_cents = 2500000
        routers_max = 2; admins_max = 3; sms_included = 100
    } $owner
    $plans = Call-Api GET "/plans" $null $owner
    if ($plans.plans.Count -ne 1) {
        throw "plan list returned $($plans.plans.Count) rows, expected 1"
    }
    $null = Call-Api PATCH "/plans/$($plan.id)" @{ support_level = "priority" } $owner
    $patchedPlan = (Call-Api GET "/plans" $null $owner).plans | Where-Object { $_.id -eq $plan.id }
    if ($patchedPlan.support_level -ne "priority") { throw "plan patch did not persist" }
    "plans                   ok  create, list, patch"

    $invoice = Call-Api POST "/invoices" @{
        business_id = $bizA.id; amount_cents = 5000; due_days = 14; description = "PG smoke invoice"
    } $owner
    if ($invoice.number -notmatch '^PCI-\d{4}-00001$') {
        throw "invoice number '$($invoice.number)' is not the first of the year"
    }
    if ($invoice.balance_cents -ne 5000) { throw "fresh invoice balance is $($invoice.balance_cents)" }
    "invoice issued          ok  $($invoice.number) balance=5000"

    $key = "pg-smoke-payment-key-0001"
    $pay = Call-Api POST "/invoices/$($invoice.id)/payments" @{
        amount_cents = 1000; method = "cash"; idempotency_key = $key
    } $owner
    if ($pay.balance_cents -ne 4000) { throw "expected balance 4000 after payment, got $($pay.balance_cents)" }
    if ($pay.replayed) { throw "the first payment reported a replay" }
    $replay = Call-Api POST "/invoices/$($invoice.id)/payments" @{
        amount_cents = 1000; method = "cash"; idempotency_key = $key
    } $owner
    if (-not $replay.replayed) { throw "idempotent replay was not reported as replayed" }
    if ($replay.receipt_number -ne $pay.receipt_number) { throw "replay returned a different receipt" }
    if ($replay.balance_cents -ne 4000) { throw "replay changed the balance" }
    "payment and replay      ok  receipt=$($pay.receipt_number) balance=4000"

    $ledger = Call-Api GET "/invoices/$($invoice.id)" $null $owner
    if ($ledger.invoice.paid_cents -ne 1000) {
        throw "invoice paid_cents is $($ledger.invoice.paid_cents), expected 1000"
    }
    if ($ledger.payments.Count -ne 1) {
        throw "invoice reports $($ledger.payments.Count) payments, expected 1"
    }
    "invoice ledger          ok  paid_cents=1000 status=$($ledger.invoice.status)"

    Expect-Status { Call-Api POST "/invoices/$($invoice.id)/payments" @{
        amount_cents = 999999; method = "cash"; idempotency_key = "pg-smoke-overpay-0001"
    } $owner } 409 "overpayment refusal"

    $gatewayCode = Error-Code { Call-Api POST "/invoices/$($invoice.id)/payments" @{
        amount_cents = 100; method = "mpesa_stk"; idempotency_key = "pg-smoke-gateway-0001"
    } $owner }
    if ($gatewayCode -ne "gateway_verification_required") {
        throw "expected gateway_verification_required, got '$gatewayCode'"
    }
    "payment refusals        ok  overpay 409, gateway 422"

    Expect-Status { Call-Api POST "/invoices/$($invoice.id)/void" $null $owner } 409 "void an invoice with payments"
    $voidInvoice = Call-Api POST "/invoices" @{ business_id = $bizA.id; amount_cents = 2000 } $owner
    $voided = Call-Api POST "/invoices/$($voidInvoice.id)/void" $null $owner
    if ($voided.status -ne "void") { throw "void returned status '$($voided.status)'" }
    $voidRead = Call-Api GET "/invoices/$($voidInvoice.id)" $null $owner
    if ($voidRead.invoice.status -ne "void") { throw "void did not persist" }
    "invoice void            ok  unpaid voided, paid refused"

    $invoices = Call-Api GET "/invoices" $null $owner
    if ($invoices.invoices.Count -ne 2) {
        throw "invoice list returned $($invoices.invoices.Count) rows, expected 2"
    }
    $payments = Call-Api GET "/payments" $null $owner
    if ($payments.payments.Count -ne 1) {
        throw "payment list returned $($payments.payments.Count) rows, expected 1"
    }
    "invoice and pay lists   ok  2 invoices, 1 payment"

    # A tenant pays its own platform invoice. The write runs as netcore_app:
    # the invoice lookup is filtered by business, the insert carries the same
    # business_id, and row-level security admits both. Another tenant sees a
    # 404 rather than a payment on someone else's invoice.
    $tenantInvoice = Call-Api POST "/invoices" @{
        business_id = $bizA.id; amount_cents = 3000; description = "PG tenant payment"
    } $owner
    $loginB = Call-Api POST "/auth/login" @{ username = "pg-owner-b"; password = $bizPassword }
    $tokenB = $loginB.token
    Expect-Status { Call-Api GET "/invoices/$($tenantInvoice.id)" $null $tokenB } 404 "cross-tenant invoice read"
    Expect-Status { Call-Api POST "/invoices/$($tenantInvoice.id)/payments" @{
        amount_cents = 100; method = "cash"; idempotency_key = "pg-smoke-cross-tenant-0001"
    } $tokenB } 404 "cross-tenant payment"

    $loginA4 = Call-Api POST "/auth/login" @{ username = "pg-owner-a"; password = $bizPassword3 }
    $tokenA4 = $loginA4.token
    $tenantPay = Call-Api POST "/invoices/$($tenantInvoice.id)/payments" @{
        amount_cents = 500; method = "cash"; idempotency_key = "pg-smoke-tenant-0001"
    } $tokenA4
    if ($tenantPay.balance_cents -ne 2500) {
        throw "tenant payment left balance $($tenantPay.balance_cents), expected 2500"
    }
    $tenantInvoices = Call-Api GET "/invoices" $null $tokenA4
    if ($tenantInvoices.invoices.Count -ne 3) {
        throw "business A sees $($tenantInvoices.invoices.Count) invoices, expected 3"
    }
    $tenantPayments = Call-Api GET "/payments" $null $tokenA4
    if ($tenantPayments.payments.Count -ne 2) {
        throw "business A sees $($tenantPayments.payments.Count) payments, expected 2"
    }
    $emptyB = Call-Api GET "/invoices" $null $tokenB
    if ($emptyB.invoices.Count -ne 0) {
        throw "business B sees $($emptyB.invoices.Count) invoices, expected none"
    }
    "tenant billing          ok  own invoice paid, lists scoped, cross-tenant 404"

    $license = Call-Api POST "/licenses" @{
        business_id = $bizA.id; plan_id = $plan.id; billing_period = "monthly"
    } $owner
    $sig = $license.license.signature
    if (-not $sig -or $sig.Length -ne 128) { throw "licence signature is not 64 bytes of hex" }
    if ($license.license.claims.business_id -ne $bizA.id) {
        throw "licence claims carry the wrong business"
    }
    $pub = Call-Api GET "/license-public-key" $null $owner
    if ($pub.algorithm -ne "ed25519" -or $pub.public_key -notmatch '^[0-9a-f]{64}$') {
        throw "license-public-key did not return ed25519 and 64 hex characters"
    }
    $licenses = Call-Api GET "/licenses?business_id=$($bizA.id)" $null $owner
    if ($licenses.licenses.Count -ne 1) {
        throw "licence list returned $($licenses.licenses.Count) rows, expected 1"
    }
    if ($licenses.licenses[0].edition -ne "professional") {
        throw "licence list edition is '$($licenses.licenses[0].edition)'"
    }
    $licenceDetail = Call-Api GET "/licenses/$($license.license.id)" $null $owner
    if ($licenceDetail.license.claims.plan_id -ne $plan.id) {
        throw "licence detail carries the wrong plan"
    }
    "licence issued          ok  sig=64B, public key 64 hex, list and detail"

    $licensed = Call-Api GET "/businesses/$($bizA.id)" $null $owner
    if ($licensed.license.edition -ne "professional") {
        throw "business detail licence edition is '$($licensed.license.edition)'"
    }
    if ($licensed.subscriptions.Count -ne 1) {
        throw "business detail has $($licensed.subscriptions.Count) subscriptions, expected 1"
    }
    "business detail         ok  licence=professional subscriptions=1"

    $null = Call-Api POST "/licenses/$($license.license.id)/revoke" $null $owner
    $revoked = Call-Api GET "/licenses/$($license.license.id)" $null $owner
    if ($revoked.license.status -ne "revoked") { throw "revoke did not persist" }
    "licence revoke          ok  status=revoked"

    $dash = Call-Api GET "/dashboard" $null $owner
    if ($dash.businesses -ne 2) { throw "dashboard businesses=$($dash.businesses), expected 2" }
    if ($dash.active_subscriptions -ne 1) {
        throw "dashboard active_subscriptions=$($dash.active_subscriptions), expected 1"
    }
    if ($dash.mrr_cents -ne 250000) { throw "dashboard mrr_cents=$($dash.mrr_cents), expected 250000" }
    if ($dash.outstanding_cents -ne 6500) {
        throw "dashboard outstanding_cents=$($dash.outstanding_cents), expected 6500"
    }
    if ($dash.open_tickets -ne 0) { throw "dashboard open_tickets=$($dash.open_tickets), expected 0" }
    "dashboard               ok  mrr=250000 outstanding=6500"

    $dashA = Call-Api GET "/dashboard" $null $tokenA4
    if ($dashA.scope -ne "business") { throw "business dashboard scope='$($dashA.scope)'" }
    if ($dashA.businesses -ne 1) { throw "business dashboard businesses=$($dashA.businesses)" }
    if ($dashA.mrr_cents -ne 250000) {
        throw "business dashboard mrr_cents=$($dashA.mrr_cents), expected 250000"
    }
    if ($dashA.outstanding_cents -ne 6500) {
        throw "business dashboard outstanding=$($dashA.outstanding_cents), expected 6500"
    }
    "business dashboard      ok  one business, own mrr=250000 outstanding=6500"

    $auditA = Call-Api GET "/audit?limit=200" $null $tokenA4
    if ($auditA.entries.Count -lt 3) {
        throw "business audit returned $($auditA.entries.Count) rows, expected its own trail"
    }
    foreach ($entry in $auditA.entries) {
        if ($entry.business_id -ne $bizA.id) {
            throw "business audit leaked a row for '$($entry.business_id)'"
        }
    }
    "business audit          ok  $($auditA.entries.Count) rows, all scoped"

    $audit = Call-Api GET "/audit?limit=200" $null $owner
    $actions = $audit.entries | ForEach-Object { $_.action }
    foreach ($needed in @(
        "business.created", "business.updated", "business.status",
        "support.ticket_opened", "settings.updated", "plan.created",
        "invoice.issued", "invoice.payment_recorded", "invoice.voided",
        "license.issued", "license.revoked"
    )) {
        if ($actions -notcontains $needed) { throw "audit log is missing $needed" }
    }
    "audit trail             ok  platform and billing actions present"

    $auditSql = "SELECT COUNT(*) FROM audit_log WHERE action IN ('user.created','user.updated','auth.password_changed')"
    $r = Invoke-Native $psql @("-h", "127.0.0.1", "-p", "$PgPort", "-U", "postgres", "-d", $pgDb, "-t", "-A", "-c", $auditSql)
    if ($r.Code -ne 0) { throw "audit query failed (exit $($r.Code)):`n$($r.Output)" }
    $auditCount = $r.Output.Trim()
    if ([int]$auditCount -lt 5) {
        throw "audit_log has $auditCount user/password rows, expected at least 5"
    }
    "audit log               ok  $auditCount control-plane rows in postgres"

    # Prove row-level security on its own, without the service. The app role
    # with no tenant setting sees nothing; scoped to business A it sees A's
    # rows. This is the database half of the isolation the HTTP checks above
    # exercise through the service.
    $rlsSql = "SET ROLE netcore_app; " +
              "SELECT COUNT(*) FROM platform_invoices; " +
              "SELECT set_config('netcore.business_id', '$($bizA.id)', false); " +
              "SELECT COUNT(*) FROM platform_invoices; " +
              "SELECT COUNT(*) FROM businesses; " +
              "SELECT COUNT(*) FROM users;"
    $r = Invoke-Native $psql @("-h", "127.0.0.1", "-p", "$PgPort", "-U", "postgres", "-d", $pgDb, "-t", "-A", "-c", $rlsSql)
    if ($r.Code -ne 0) { throw "RLS query failed (exit $($r.Code)):`n$($r.Output)" }
    $lines = @($r.Output -split "`r?`n" | ForEach-Object { $_.Trim() } | Where-Object { $_ -ne "" })
    $counts = @($lines | Where-Object { $_ -match '^\d+$' })
    if ($counts.Count -ne 4) {
        throw "RLS query returned $($lines.Count) lines and $($counts.Count) counts:`n$($r.Output)"
    }
    if ($counts[0] -ne "0") { throw "netcore_app saw $($counts[0]) invoices before a tenant was set" }
    if ($counts[1] -ne "3") { throw "netcore_app saw $($counts[1]) invoices for business A, expected 3" }
    if ($counts[2] -ne "1") { throw "netcore_app saw $($counts[2]) businesses for business A, expected 1" }
    if ($counts[3] -ne "2") { throw "netcore_app saw $($counts[3]) users for business A, expected 2" }
    "rls proof               ok  bare app role 0 rows; scoped 3 invoices / 1 business / 2 users"

    if ($Playwright) {
        $node = $NodeBin
        if (-not $node) {
            $cmd = Get-Command node -ErrorAction SilentlyContinue
            if ($cmd) { $node = Split-Path -Parent $cmd.Source }
        }
        if (-not $node -or -not (Test-Path (Join-Path $node "npm.cmd"))) {
            throw "node/npm not found; pass -NodeBin <directory containing node.exe and npm.cmd>"
        }

        # The browser harness starts its own Central and seeds the owner on an
        # empty database. Give it one: same cluster, separate database, same
        # schema and grants.
        $e2eDb = "netcore_central_e2e"
        $r = Invoke-Native $createdb @("-h", "127.0.0.1", "-p", "$PgPort", "-U", "postgres", $e2eDb)
        if ($r.Code -ne 0) { throw "e2e createdb failed (exit $($r.Code)):`n$($r.Output)" }
        foreach ($migration in $migrations) {
            $r = Invoke-Native $psql @("-h", "127.0.0.1", "-p", "$PgPort", "-U", "postgres", "-d", $e2eDb, "-v", "ON_ERROR_STOP=1", "-q", "-f", $migration)
            if ($r.Code -ne 0) { throw "e2e schema apply failed on $(Split-Path -Leaf $migration) (exit $($r.Code)):`n$($r.Output)" }
        }
        $r = Invoke-Native $psql @("-h", "127.0.0.1", "-p", "$PgPort", "-U", "postgres", "-d", $e2eDb, "-v", "ON_ERROR_STOP=1", "-q", "-f", $bootstrap)
        if ($r.Code -ne 0) { throw "e2e bootstrap failed (exit $($r.Code)):`n$($r.Output)" }

        $env:NETCORE_CENTRAL_DATABASE_URL = "postgres://${pgUser}:${pgPassword}@127.0.0.1:$PgPort/$e2eDb"
        $env:NETCORE_CENTRAL_MIGRATE = "0"
        $env:NETCORE_CENTRAL_EXE = $CentralExe
        $env:PATH = "$node;$env:PATH"
        $webDir = Join-Path $repo "web"
        $e2e = Invoke-Npm -NodeDir $node -WorkDir $webDir -Arguments @("run", "e2e:central")
        $e2eOut = $e2e.Output
        if ($e2e.Code -ne 0) { throw "e2e:central failed (exit $($e2e.Code)):`n$e2eOut" }
        ($e2eOut -split "`n" | Select-Object -Last 5) | ForEach-Object { $_.TrimEnd() }
        "browser gate            ok  e2e:central passed against postgres"

        if ($Paid) {
            if (-not $AgentExe) { throw "-Paid needs -AgentExe <netcore-agent.exe>" }
            if (-not (Test-Path $AgentExe)) { throw "agent binary not found: $AgentExe" }
            # The paid suite brings up Central and a licensed agent, then drives
            # the router console. Central runs on a second empty PG database;
            # the agent keeps its own SQLite like a real appliance. Empty on
            # purpose: the harness seeds the platform owner itself.
            $paidDb = "netcore_central_e2e_paid"
            $r = Invoke-Native $createdb @("-h", "127.0.0.1", "-p", "$PgPort", "-U", "postgres", $paidDb)
            if ($r.Code -ne 0) { throw "paid createdb failed (exit $($r.Code)):`n$($r.Output)" }
            foreach ($migration in $migrations) {
                $r = Invoke-Native $psql @("-h", "127.0.0.1", "-p", "$PgPort", "-U", "postgres", "-d", $paidDb, "-v", "ON_ERROR_STOP=1", "-q", "-f", $migration)
                if ($r.Code -ne 0) { throw "paid schema apply failed on $(Split-Path -Leaf $migration) (exit $($r.Code)):`n$($r.Output)" }
            }
            $r = Invoke-Native $psql @("-h", "127.0.0.1", "-p", "$PgPort", "-U", "postgres", "-d", $paidDb, "-v", "ON_ERROR_STOP=1", "-q", "-f", $bootstrap)
            if ($r.Code -ne 0) { throw "paid bootstrap failed (exit $($r.Code)):`n$($r.Output)" }

            $env:NETCORE_CENTRAL_DATABASE_URL = "postgres://${pgUser}:${pgPassword}@127.0.0.1:$PgPort/$paidDb"
            $env:NETCORE_AGENT_EXE = (Resolve-Path $AgentExe).Path
            $paidRun = Invoke-Npm -NodeDir $node -WorkDir $webDir -Arguments @("run", "e2e:paid")
            $paidOut = $paidRun.Output
            if ($paidRun.Code -ne 0) { throw "e2e:paid failed (exit $($paidRun.Code)):`n$paidOut" }
            ($paidOut -split "`n" | Select-Object -Last 5) | ForEach-Object { $_.TrimEnd() }
            "paid browser gate       ok  e2e:paid passed with central on postgres"
        }
    }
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