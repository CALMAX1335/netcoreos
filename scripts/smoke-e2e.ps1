# NetCore end-to-end licence smoke test (Windows PowerShell).
#
# Proves the commercial chain across two real processes:
#
#   Central (signing key) -> signs a Professional licence for a business
#   -> licence JSON written to disk
#   -> agent starts with NETCORE_LICENSE_FILE and NETCORE_LICENSE_PUBKEY
#   -> agent verifies the Ed25519 signature offline and unlocks paid modules
#   -> the CLI, against that agent, creates a customer, lists invoices,
#      records a payment, verifies the balance and exports a backup
#   -> a hotspot user can be created, which Community refuses.
#
# Nothing here is simulated. If any step disagrees, the script fails and
# prints both service logs.
#
# Usage:
#   powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts/smoke-e2e.ps1

param(
    [string]$CentralExe = "$PSScriptRoot\..\target\debug\netcore-central.exe",
    [string]$AgentExe = "$PSScriptRoot\..\target\debug\netcore-agent.exe",
    [string]$CliExe = "$PSScriptRoot\..\target\debug\netcore.exe",
    [string]$Root = "$env:TEMP\netcore-e2e",
    [int]$CentralPort = 19091,
    [int]$AgentPort = 18083
)

$ErrorActionPreference = "Stop"

foreach ($exe in @($CentralExe, $AgentExe, $CliExe)) {
    if (-not (Test-Path $exe)) {
        throw "binary not found: $exe (run: cargo build --workspace)"
    }
}
$CentralExe = (Resolve-Path $CentralExe).Path
$AgentExe = (Resolve-Path $AgentExe).Path
$CliExe = (Resolve-Path $CliExe).Path

if (Test-Path $Root) { Remove-Item $Root -Recurse -Force }
$centralDir = Join-Path $Root "central"
$agentDir = Join-Path $Root "agent"
$cliAppData = Join-Path $Root "appdata"
New-Item -ItemType Directory -Path $centralDir, $agentDir, $cliAppData -Force | Out-Null

$ownerPassword = "E2E-Central-Owner-2026"
$agentPassword = "E2E-Agent-Admin-2026"
# 32 bytes of 0x22, hex. Smoke-only key. Never reuse outside this run.
$signingKey = ("22" * 32)

$centralUrl = "http://127.0.0.1:$CentralPort"
$agentUrl = "http://127.0.0.1:$AgentPort"
$licenseFile = Join-Path $Root "licence.json"

$origAppData = $env:APPDATA
$centralProc = $null
$agentProc = $null

function Wait-Health {
    param([string]$Base, [string]$Name)
    for ($i = 0; $i -lt 80; $i++) {
        try {
            $h = Invoke-RestMethod -Uri "$Base/healthz" -TimeoutSec 2
            if ($h.status -eq "ok") { return $h }
        } catch { }
        Start-Sleep -Milliseconds 250
    }
    throw "$Name did not answer /healthz"
}

function Call-Api {
    param([string]$Base, [string]$Method, [string]$Path, $Body, [string]$Token)
    $uri = "$Base/api/v1$Path"
    $headers = @{}
    if ($Token) { $headers["Authorization"] = "Bearer $Token" }
    $req = @{ Method = $Method; Uri = $uri; Headers = $headers; TimeoutSec = 15 }
    if ($null -ne $Body) {
        $req["ContentType"] = "application/json"
        $req["Body"] = ($Body | ConvertTo-Json -Depth 10)
    }
    Invoke-RestMethod @req
}

function Assert-Contains {
    param([string]$Text, [string]$Needle, [string]$Label)
    if ($Text -notmatch [regex]::Escape($Needle)) {
        throw "$Label expected '$Needle' in output:`n$Text"
    }
    "$Label  ok  contains '$Needle'"
}

function Invoke-Cli {
    param([string[]]$Arguments, [string]$Label)
    $out = & $CliExe --url $agentUrl @Arguments 2>&1 | Out-String
    if ($LASTEXITCODE -ne 0) { throw "CLI $Label failed:`n$out" }
    $out
}

$failed = $false
try {
    # ---- Central: sign a licence -----------------------------------------
    $env:NETCORE_DEV = "1"
    $env:NETCORE_BIND = "127.0.0.1:$CentralPort"
    $env:NETCORE_DATA_DIR = $centralDir
    $env:NETCORE_DB = Join-Path $centralDir "central.db"
    $env:NETCORE_CENTRAL_ADMIN_PASSWORD = $ownerPassword
    $env:NETCORE_LICENSE_SIGNING_KEY = $signingKey
    $env:RUST_LOG = "warn"
    $centralLog = Join-Path $centralDir "central.log"
    $centralProc = Start-Process -FilePath $CentralExe -RedirectStandardOutput $centralLog `
        -RedirectStandardError "$centralLog.err" -PassThru -NoNewWindow

    Wait-Health $centralUrl "central" | Out-Null
    "central health          ok"

    $login = Call-Api $centralUrl POST "/auth/login" @{ username = "owner"; password = $ownerPassword }
    $owner = $login.token
    "central login           ok  role=$($login.user.role)"

    $pub = Call-Api $centralUrl GET "/license-public-key" $null $owner
    if ($pub.algorithm -ne "ed25519") { throw "unexpected licence algorithm '$($pub.algorithm)'" }
    if ($pub.public_key -notmatch '^[0-9a-f]{64}$') { throw "public key is not 32 bytes of hex: $($pub.public_key)" }
    "public key              ok  $($pub.public_key.Substring(0,16))... (64 hex chars)"

    $plan = Call-Api $centralUrl POST "/plans" @{
        name = "E2E Professional"; edition = "professional"
        price_monthly_cents = 250000; price_quarterly_cents = 700000; price_annual_cents = 2500000
        routers_max = 2; admins_max = 3
    } $owner

    $biz = Call-Api $centralUrl POST "/businesses" @{
        name = "E2E ISP"; business_type = "isp"; country = "KE"
        contact_person = "Eve"; email = "eve@example.test"; phone = "254700000003"
    } $owner

    $issued = Call-Api $centralUrl POST "/licenses" @{
        business_id = $biz.id; plan_id = $plan.id; billing_period = "monthly"
    } $owner
    if (-not $issued.license.signature -or $issued.license.signature.Length -ne 128) {
        throw "licence signature is not 64 bytes of hex"
    }
    # The exact document an agent verifies: claims plus signature.
    # WriteAllText emits no BOM; serde_json rejects one.
    $licenseJson = @{ claims = $issued.license.claims; signature = $issued.license.signature } |
        ConvertTo-Json -Depth 10
    [IO.File]::WriteAllText($licenseFile, $licenseJson, (New-Object System.Text.UTF8Encoding($false)))
    "licence signed          ok  $($issued.license.id) edition=$($issued.license.claims.edition)"

    # ---- Agent: verify the licence and unlock paid modules ---------------
    $env:NETCORE_BIND = "127.0.0.1:$AgentPort"
    $env:NETCORE_DATA_DIR = $agentDir
    $env:NETCORE_DB = Join-Path $agentDir "agent.db"
    $env:NETCORE_TENANT = "e2e"
    $env:NETCORE_ADMIN_PASSWORD = $agentPassword
    $env:NETCORE_LICENSE_FILE = $licenseFile
    $env:NETCORE_LICENSE_PUBKEY = $pub.public_key
    $agentLog = Join-Path $agentDir "agent.log"
    $agentProc = Start-Process -FilePath $AgentExe -RedirectStandardOutput $agentLog `
        -RedirectStandardError "$agentLog.err" -PassThru -NoNewWindow

    Wait-Health $agentUrl "agent" | Out-Null
    "agent health            ok"

    $httpLogin = Call-Api $agentUrl POST "/auth/login" @{ username = "admin"; password = $agentPassword }
    $token = $httpLogin.token

    $lic = Call-Api $agentUrl GET "/system/license" $null $token
    if ($lic.edition -ne "professional") { throw "agent reports edition '$($lic.edition)', expected professional" }
    if (-not $lic.commercial_valid) { throw "agent says the licence is not commercially valid" }
    if ($lic.features -notcontains "hotspot" -or $lic.features -notcontains "billing") {
        throw "paid modules missing from entitlements: $($lic.features -join ', ')"
    }
    "agent verified licence  ok  edition=professional commercial_valid=true modules=[$($lic.features -join ', ')]"

    # ---- CLI against the licensed agent ----------------------------------
    $env:APPDATA = $cliAppData
    $agentPassword | & $CliExe --url $agentUrl login --username admin --password-stdin 2>&1 | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "CLI login failed" }
    "cli login               ok"

    $licenseOut = Invoke-Cli @("license") "license"
    Assert-Contains $licenseOut "edition          professional" "cli license edition"
    Assert-Contains $licenseOut "core always on   true" "cli core always on"

    $statusOut = Invoke-Cli @("status") "status"
    Assert-Contains $statusOut "adapter   mock" "cli status adapter"
    Assert-Contains $statusOut "edition   professional" "cli status edition"

    $ifaceOut = Invoke-Cli @("interfaces") "interfaces"
    Assert-Contains $ifaceOut "eth0" "cli interfaces"

    $addOut = Invoke-Cli @(
        "customers", "add", "--name", "E2E Customer", "--phone", "254700111222",
        "--email", "customer@example.test") "customers add"
    if ($addOut -notmatch 'created ([\w-]+) \(([0-9a-f-]{36})\)') {
        throw "could not parse the created customer: $addOut"
    }
    $account = $Matches[1]
    $customerId = $Matches[2]
    "cli customer add        ok  $account ($customerId)"

    $listOut = Invoke-Cli @("customers") "customers"
    Assert-Contains $listOut "E2E Customer" "cli customer list"

    $pkg = Call-Api $agentUrl POST "/billing/packages" @{
        name = "E2E Hotspot Hour"; kind = "hotspot"; price_cents = 5000
        period_days = 1; data_cap_mb = 1024; down_kbps = 5000; up_kbps = 2000; grace_days = 0
    } $token
    "package created         ok  $($pkg.id)"

    $invoice = Call-Api $agentUrl POST "/billing/invoices" @{
        customer_id = $customerId; due_days = 7
        lines = @(@{ description = "E2E monthly service"; quantity = 1; unit_price_cents = 5000 })
    } $token
    "invoice issued          ok  $($invoice.number) total=$($invoice.total_cents)"

    $invoicesOut = Invoke-Cli @("invoices") "invoices"
    Assert-Contains $invoicesOut $invoice.number "cli invoice list"

    $payOut = Invoke-Cli @("pay", $invoice.id, "--amount-cents", "1000", "--method", "cash") "pay"
    Assert-Contains $payOut "balance 4000" "cli payment balance"

    $afterOut = Invoke-Cli @("invoices") "invoices after payment"
    if ($afterOut -notmatch [regex]::Escape($invoice.number) + '.*balance\s+4000') {
        throw "invoice list does not show balance 4000 after payment:`n$afterOut"
    }
    "cli invoice ledger      ok  balance 4000 after payment"

    $backupPath = Join-Path $Root "e2e-backup.bin"
    $backupOut = Invoke-Cli @(
        "backup", "--out", $backupPath, "--passphrase", "e2e-backup-passphrase-2026") "backup"
    Assert-Contains $backupOut "redacted" "cli backup redacted"
    $backupSize = (Get-Item $backupPath).Length
    if ($backupSize -lt 500) { throw "backup is only $backupSize bytes" }
    "cli backup export       ok  $backupSize bytes"

    # Hotspot was refused in Community by the agent smoke; here it must pass.
    $hs = Call-Api $agentUrl POST "/hotspot/users" @{
        username = "e2e-wifi"; password = "E2E-Wifi-Pass-2026"; package_id = $pkg.id
    } $token
    "hotspot module          ok  user $($hs.id) created under a paid licence"
}
catch {
    $failed = $true
    "E2E FAILED: $($_.Exception.Message)"
    foreach ($pair in @(@($centralLog, "central"), @($agentLog, "agent"))) {
        $log = $pair[0]
        if ($log -and (Test-Path $log)) {
            "--- $($pair[1]) log"
            Get-Content $log -Tail 25
        }
        if ($log -and (Test-Path "$log.err")) {
            "--- $($pair[1]) stderr"
            Get-Content "$log.err" -Tail 25
        }
    }
}
finally {
    foreach ($p in @($centralProc, $agentProc)) {
        if ($p -and -not $p.HasExited) {
            Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue
            $p.WaitForExit(5000) | Out-Null
        }
    }
    Get-ChildItem Env:NETCORE_* | ForEach-Object { Remove-Item "Env:$($_.Name)" -ErrorAction SilentlyContinue }
    $env:APPDATA = $origAppData
    if (Test-Path $Root) { Remove-Item $Root -Recurse -Force -ErrorAction SilentlyContinue }
}

if ($failed) { exit 1 }
"e2e: all checks passed"
