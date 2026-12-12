# NetCore Central smoke test (Windows PowerShell).
#
# Starts Central against a throwaway SQLite database with a deterministic
# Ed25519 signing key, then drives the real HTTP surface:
#
#   owner login -> plan -> two businesses -> invoice -> manual payment
#   -> idempotent replay -> overpayment refusal -> gateway-method refusal
#   -> second business tries to read and pay the first business's invoice
#   -> licence issuance -> public key -> business detail -> dashboard
#   -> settings round-trip -> support ticket body and resolution
#   -> second business tries to read the first business's ticket
#
# The cross-tenant checks are the point: they prove the scope filter in the
# service, not in a UI. Every assertion is made against a response; nothing is
# simulated.
#
# Usage:
#   powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts/smoke-central.ps1

param(
    [string]$CentralExe = "$PSScriptRoot\..\target\debug\netcore-central.exe",
    [string]$DataDir = "$env:TEMP\netcore-central-smoke",
    [int]$Port = 19090
)

$ErrorActionPreference = "Stop"

if (-not (Test-Path $CentralExe)) {
    throw "central binary not found: $CentralExe (run: cargo build -p netcore-central)"
}
$CentralExe = (Resolve-Path $CentralExe).Path

if (Test-Path $DataDir) { Remove-Item $DataDir -Recurse -Force }
New-Item -ItemType Directory -Path $DataDir | Out-Null

$ownerPassword = "Central-Smoke-Owner-2026"
$businessPassword = "Central-Smoke-Biz-2026"
# 32 bytes of 0x11, hex. This key signs smoke licences only; it is never a
# production key and never leaves this temporary process.
$signingKey = ("11" * 32)

$env:NETCORE_DEV = "1"
$env:NETCORE_BIND = "127.0.0.1:$Port"
$env:NETCORE_DATA_DIR = $DataDir
$env:NETCORE_DB = Join-Path $DataDir "central.db"
$env:NETCORE_CENTRAL_ADMIN_PASSWORD = $ownerPassword
$env:NETCORE_LICENSE_SIGNING_KEY = $signingKey
$env:RUST_LOG = "warn"

$log = Join-Path $DataDir "central.log"
$proc = Start-Process -FilePath $CentralExe -RedirectStandardOutput $log -RedirectStandardError "$log.err" -PassThru -NoNewWindow

function Wait-Health {
    for ($i = 0; $i -lt 80; $i++) {
        try {
            $h = Invoke-RestMethod -Uri "http://127.0.0.1:$Port/healthz" -TimeoutSec 2
            if ($h.status -eq "ok") { return $h }
        } catch { }
        Start-Sleep -Milliseconds 250
    }
    throw "central did not answer /healthz; see $log and $log.err"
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
    "healthz                 ok  product=$($health.product) version=$($health.version)"

    $login = Call-Api POST "/auth/login" @{ username = "owner"; password = $ownerPassword }
    if (-not $login.token) { throw "owner login returned no token" }
    $owner = $login.token
    "login (platform owner)  ok  role=$($login.user.role)"

    $plan = Call-Api POST "/plans" @{
        name = "Professional Monthly"; edition = "professional"
        price_monthly_cents = 250000; price_quarterly_cents = 700000; price_annual_cents = 2500000
        routers_max = 2; admins_max = 3; sms_included = 100
    } $owner
    "plan created            ok  id=$($plan.id)"

    $bizA = Call-Api POST "/businesses" @{
        name = "Smoke ISP A"; business_type = "isp"; country = "KE"
        contact_person = "Alice"; email = "alice@example.test"; phone = "254700000001"
    } $owner
    $bizB = Call-Api POST "/businesses" @{
        name = "Smoke ISP B"; business_type = "isp"; country = "KE"
        contact_person = "Bob"; email = "bob@example.test"; phone = "254700000002"
    } $owner
    "businesses created      ok  A=$($bizA.id) B=$($bizB.id)"

    # Created before the cross-tenant checks so the ticket-scope assertion
    # below has a real id. An empty id would 404 for the wrong reason.
    $ticket = Call-Api POST "/support/tickets" @{
        business_id = $bizA.id; subject = "Smoke ticket"; body = "Router down since 08:10"
    } $owner

    $invoice = Call-Api POST "/invoices" @{
        business_id = $bizA.id; amount_cents = 5000; due_days = 14; description = "Smoke invoice"
    } $owner
    "invoice issued          ok  $($invoice.number) balance=$($invoice.balance_cents)"

    $key = "smoke-payment-key-0001"
    $pay = Call-Api POST "/invoices/$($invoice.id)/payments" @{
        amount_cents = 1000; method = "cash"; idempotency_key = $key
    } $owner
    "manual payment          ok  receipt=$($pay.receipt_number) balance=$($pay.balance_cents) replayed=$($pay.replayed)"
    if ($pay.balance_cents -ne 4000) { throw "expected balance 4000 after payment, got $($pay.balance_cents)" }

    $replay = Call-Api POST "/invoices/$($invoice.id)/payments" @{
        amount_cents = 1000; method = "cash"; idempotency_key = $key
    } $owner
    if (-not $replay.replayed) { throw "idempotent replay was not reported as replayed" }
    if ($replay.receipt_number -ne $pay.receipt_number) { throw "replay returned a different receipt" }
    if ($replay.balance_cents -ne 4000) { throw "replay changed the balance" }
    "idempotent replay       ok  same receipt, balance unchanged"

    $state = Call-Api GET "/invoices/$($invoice.id)" $null $owner
    if ($state.invoice.paid_cents -ne 1000) { throw "invoice paid_cents is $($state.invoice.paid_cents), expected 1000" }
    "invoice ledger          ok  paid_cents=1000 status=$($state.invoice.status)"

    Expect-Status { Call-Api POST "/invoices/$($invoice.id)/payments" @{
        amount_cents = 999999; method = "cash"; idempotency_key = "smoke-overpay-0001"
    } $owner } 409 "overpayment refusal"

    $gatewayCode = Error-Code { Call-Api POST "/invoices/$($invoice.id)/payments" @{
        amount_cents = 100; method = "mpesa_stk"; idempotency_key = "smoke-gateway-0001"
    } $owner }
    if ($gatewayCode -ne "gateway_verification_required") {
        throw "expected gateway_verification_required, got '$gatewayCode'"
    }
    "gateway refusal         ok  422 gateway_verification_required"

    $userB = Call-Api POST "/users" @{
        username = "smoke-b-owner"; password = $businessPassword
        role = "business_owner"; business_id = $bizB.id
    } $owner
    $loginB = Call-Api POST "/auth/login" @{ username = "smoke-b-owner"; password = $businessPassword }
    $tokenB = $loginB.token
    "business B login        ok  user=$($userB.id) role=$($loginB.user.role)"

    Expect-Status { Call-Api GET "/invoices/$($invoice.id)" $null $tokenB } 404 "cross-tenant invoice read"
    Expect-Status { Call-Api POST "/invoices/$($invoice.id)/payments" @{
        amount_cents = 100; method = "cash"; idempotency_key = "smoke-cross-tenant-0001"
    } $tokenB } 404 "cross-tenant payment"
    Expect-Status { Call-Api GET "/support/tickets/$($ticket.id)" $null $tokenB } 404 "cross-tenant ticket read"

    $listB = Call-Api GET "/invoices" $null $tokenB
    if ($listB.invoices.Count -ne 0) { throw "business B sees $($listB.invoices.Count) invoices, expected 0" }
    "business B invoice list ok  empty"

    $license = Call-Api POST "/licenses" @{
        business_id = $bizA.id; plan_id = $plan.id; billing_period = "monthly"
    } $owner
    $sig = $license.license.signature
    if (-not $sig -or $sig.Length -ne 128) { throw "licence signature is not 64 bytes of hex" }
    if ($license.license.claims.business_id -ne $bizA.id) { throw "licence claims carry the wrong business" }
    "licence issued          ok  id=$($license.license.id) edition=$($license.license.claims.edition) sig=64B"

    $pub = Call-Api GET "/license-public-key" $null $owner
    if ($pub.algorithm -ne "ed25519" -or $pub.public_key -notmatch '^[0-9a-f]{64}$') {
        throw "license-public-key did not return ed25519 and 64 hex characters"
    }
    "public key              ok  ed25519 64 hex"

    # Regression: the business detail query joined licences to plans for the
    # edition, but an earlier version selected `edition` from licences and
    # answered 500 on every licensed business.
    $detail = Call-Api GET "/businesses/$($bizA.id)" $null $owner
    if ($detail.business.name -ne "Smoke ISP A") { throw "business detail returned the wrong business" }
    if ($detail.license.edition -ne "professional") {
        throw "business detail licence edition is '$($detail.license.edition)', expected professional"
    }
    if ($detail.subscriptions.Count -ne 1) {
        throw "business detail has $($detail.subscriptions.Count) subscriptions, expected 1"
    }
    if ($detail.routers.Count -ne 0) { throw "business detail invented routers" }
    "business detail         ok  licence=$($detail.license.edition) subscriptions=$($detail.subscriptions.Count)"

    $dash = Call-Api GET "/dashboard" $null $owner
    if ($dash.businesses -ne 2) { throw "dashboard businesses=$($dash.businesses), expected 2" }
    if ($dash.active_subscriptions -ne 1) {
        throw "dashboard active_subscriptions=$($dash.active_subscriptions), expected 1"
    }
    if ($dash.mrr_cents -ne 250000) { throw "dashboard mrr_cents=$($dash.mrr_cents), expected 250000" }
    if ($dash.outstanding_cents -ne 4000) {
        throw "dashboard outstanding_cents=$($dash.outstanding_cents), expected 4000"
    }
    "dashboard               ok  mrr=250000 outstanding=4000"

    $null = Call-Api PUT "/settings" @{ settings = @{ smoke_key = "smoke-value" } } $owner
    $stored = Call-Api GET "/settings" $null $owner
    $smokeSetting = $stored.settings | Where-Object { $_.key -eq "smoke_key" }
    if ($smokeSetting.value -ne "smoke-value") { throw "settings round-trip lost the value" }
    "settings                ok  round-trip"

    $ticketDetail = Call-Api GET "/support/tickets/$($ticket.id)" $null $owner
    if ($ticketDetail.ticket.body -ne "Router down since 08:10") {
        throw "ticket detail did not return the body"
    }
    $null = Call-Api PATCH "/support/tickets/$($ticket.id)" @{ status = "resolved" } $owner
    "support ticket          ok  body read, status resolved"
}
catch {
    $failed = $true
    "SMOKE FAILED: $($_.Exception.Message)"
    if (Test-Path $log) { "--- central log"; Get-Content $log -Tail 25 }
    if (Test-Path "$log.err") { "--- central stderr"; Get-Content "$log.err" -Tail 25 }
}
finally {
    if ($proc -and -not $proc.HasExited) {
        Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue
        $proc.WaitForExit(5000) | Out-Null
    }
    Get-ChildItem Env:NETCORE_* | ForEach-Object { Remove-Item "Env:$($_.Name)" -ErrorAction SilentlyContinue }
    if (Test-Path $DataDir) { Remove-Item $DataDir -Recurse -Force -ErrorAction SilentlyContinue }
}

if ($failed) { exit 1 }
"smoke: all checks passed"
