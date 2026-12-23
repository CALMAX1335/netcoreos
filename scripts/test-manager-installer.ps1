# Silent install/uninstall test for the NetCore OS Manager NSIS installer.
#
# Installs the installer with /S, checks the installed files, Add/Remove entry,
# install-path manifest key and shortcuts, launches the installed app once to
# create its WebView2 profile, then uninstalls with /S and asserts there is no
# residue: no install directory, Add/Remove entry, install-path key, WebView2
# profile or shortcuts. The router list in %APPDATA%\os.netcore.manager is left
# untouched by the uninstall hook (only the installer's "Delete app data"
# option removes that file).
#
# Requires a clean baseline: no existing install, shortcuts or local profile.
# It refuses to delete a pre-existing installation or user data.
#
# Usage:
#   .\scripts\test-manager-installer.ps1 `
#     -Installer "D:\netcore-manager-target\debug\bundle\nsis\NetCore OS Manager_1.0.0_x64-setup.exe"

param(
    [Parameter(Mandatory = $true)]
    [string]$Installer,
    [string]$InstallDir = (Join-Path $env:LOCALAPPDATA "NetCore OS Manager"),
    [string]$ProfileDir = (Join-Path $env:LOCALAPPDATA "os.netcore.manager"),
    [string]$RoamingDir = (Join-Path $env:APPDATA "os.netcore.manager"),
    [int]$InstallTimeoutSeconds = 180,
    [int]$ProfileTimeoutSeconds = 90,
    [int]$UninstallTimeoutSeconds = 120
)

$ErrorActionPreference = "Stop"

$installerPath = (Resolve-Path -LiteralPath $Installer).Path
$addRemoveKey = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\NetCore OS Manager"
$manifestKey = "HKCU:\Software\netcore\NetCore OS Manager"
$publisherKey = "HKCU:\Software\netcore"
$desktopLnk = Join-Path ([Environment]::GetFolderPath("Desktop")) "NetCore OS Manager.lnk"
$startMenuLnk = Join-Path ([Environment]::GetFolderPath("Programs")) "NetCore OS Manager.lnk"

function Wait-Until {
    param(
        [scriptblock]$Condition,
        [int]$Seconds,
        [string]$What
    )
    $deadline = (Get-Date).AddSeconds($Seconds)
    while ((Get-Date) -lt $deadline) {
        if (& $Condition) { return $true }
        Start-Sleep -Milliseconds 500
    }
    return [bool](& $Condition)
}

function Stop-InstalledManager {
    param([string]$ExePath, [string]$ProfilePath)
    Get-CimInstance Win32_Process -Filter "Name='netcore-manager.exe'" -ErrorAction SilentlyContinue |
        Where-Object { $_.ExecutablePath -eq $ExePath } |
        ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
    $profilePattern = [regex]::Escape($ProfilePath)
    Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe'" -ErrorAction SilentlyContinue |
        Where-Object { $_.CommandLine -match $profilePattern } |
        ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
}

function Assert-Absent {
    param([bool]$Present, [string]$What)
    if ($Present) { throw "residue remains after uninstall: $What" }
}

$failed = $false
$installed = $false
$installerExit = $null
$uninstallerExit = $null

try {
    # Refuse a dirty baseline: this test must not delete someone else's install
    # or profile.
    if (Test-Path -LiteralPath $InstallDir) { throw "install directory already exists: $InstallDir" }
    if (Test-Path $addRemoveKey) { throw "Add/Remove entry already exists: $addRemoveKey" }
    if (Test-Path $manifestKey) { throw "manifest key already exists: $manifestKey" }
    if (Test-Path $publisherKey) { throw "publisher key already exists: $publisherKey" }
    if (Test-Path -LiteralPath $ProfileDir) { throw "WebView2 profile already exists: $ProfileDir" }
    if (Test-Path -LiteralPath $desktopLnk) { throw "desktop shortcut already exists: $desktopLnk" }
    if (Test-Path -LiteralPath $startMenuLnk) { throw "Start Menu shortcut already exists: $startMenuLnk" }

    $roamingExisted = Test-Path -LiteralPath $RoamingDir
    $instHash = (Get-FileHash -LiteralPath $installerPath -Algorithm SHA256).Hash.ToLower()
    "installer         $([IO.Path]::GetFileName($installerPath)) ($((Get-Item -LiteralPath $installerPath).Length) bytes)"
    "sha256            $instHash"

    $inst = Start-Process -FilePath $installerPath -ArgumentList "/S" -PassThru
    $installerExit = $inst.WaitForExit($InstallTimeoutSeconds * 1000)
    if (-not $installerExit) { throw "installer did not exit within $InstallTimeoutSeconds s" }
    $installerExit = $inst.ExitCode
    if ($installerExit -ne 0) { throw "installer exited with $installerExit" }
    $installed = $true

    $exe = Join-Path $InstallDir "netcore-manager.exe"
    $loader = Join-Path $InstallDir "WebView2Loader.dll"
    $uninstaller = Join-Path $InstallDir "uninstall.exe"
    if (-not (Wait-Until -Seconds $InstallTimeoutSeconds -What "installed files" -Condition {
        (Test-Path -LiteralPath $exe) -and (Test-Path -LiteralPath $loader) -and
        (Test-Path -LiteralPath $uninstaller) -and (Test-Path $addRemoveKey)
    })) { throw "installed files or Add/Remove entry did not appear" }

    $entry = Get-ItemProperty -LiteralPath $addRemoveKey
    if ($entry.DisplayName -ne "NetCore OS Manager") { throw "unexpected DisplayName: $($entry.DisplayName)" }
    if ($entry.DisplayVersion -ne "1.0.0") { throw "unexpected DisplayVersion: $($entry.DisplayVersion)" }
    if ($entry.Publisher -ne "netcore") { throw "unexpected Publisher: $($entry.Publisher)" }
    if (-not (Test-Path $manifestKey)) { throw "install-path manifest key missing after install" }
    $manifestPath = (Get-ItemProperty -LiteralPath $manifestKey)."(default)"
    if ($manifestPath -ne $InstallDir) { throw "manifest install path '$manifestPath' does not match '$InstallDir'" }
    if (-not (Test-Path -LiteralPath $desktopLnk)) { throw "desktop shortcut missing after install" }
    if (-not (Test-Path -LiteralPath $startMenuLnk)) { throw "Start Menu shortcut missing after install" }
    "install           ok  files, Add/Remove entry, manifest key, shortcuts"

    # Launch the installed app once so the WebView2 profile exists before the
    # uninstaller runs; the hook must remove it.
    $app = Start-Process -FilePath $exe -PassThru
    $profileCreated = Wait-Until -Seconds $ProfileTimeoutSeconds -Condition {
        if ($app.HasExited) { return $false }
        Test-Path -LiteralPath (Join-Path $ProfileDir "EBWebView")
    }
    if (-not $profileCreated) {
        Stop-InstalledManager -ExePath $exe -ProfilePath $ProfileDir
        throw "installed manager did not create $ProfileDir\EBWebView"
    }
    if (-not $app.HasExited) {
        $null = $app.CloseMainWindow()
        if (-not $app.WaitForExit(5000)) { Stop-Process -Id $app.Id -Force -ErrorAction SilentlyContinue }
    }
    Start-Sleep -Seconds 2
    Stop-InstalledManager -ExePath $exe -ProfilePath $ProfileDir
    Start-Sleep -Seconds 1
    if (-not (Test-Path -LiteralPath $ProfileDir)) { throw "profile disappeared before uninstall" }
    "profile           ok  created at $ProfileDir"

    $uninst = Start-Process -FilePath $uninstaller -ArgumentList "/S" -PassThru
    if (-not (Wait-Until -Seconds $UninstallTimeoutSeconds -Condition {
        -not (Test-Path -LiteralPath $InstallDir) -and
        -not (Test-Path $addRemoveKey) -and
        -not (Test-Path -LiteralPath $ProfileDir)
    })) { throw "uninstaller left files, Add/Remove entry or profile after $UninstallTimeoutSeconds s" }
    if ($uninst.HasExited) { $uninstallerExit = $uninst.ExitCode }
    $installed = $false
    "uninstall         ok  exit $uninstallerExit"

    Assert-Absent (Test-Path -LiteralPath $InstallDir) "install directory $InstallDir"
    Assert-Absent (Test-Path $addRemoveKey) "Add/Remove key $addRemoveKey"
    Assert-Absent (Test-Path $manifestKey) "install-path manifest key $manifestKey"
    Assert-Absent (Test-Path -LiteralPath $ProfileDir) "WebView2 profile $ProfileDir"
    Assert-Absent (Test-Path -LiteralPath $desktopLnk) "desktop shortcut $desktopLnk"
    Assert-Absent (Test-Path -LiteralPath $startMenuLnk) "Start Menu shortcut $startMenuLnk"
    if (-not $roamingExisted -and (Test-Path -LiteralPath $RoamingDir)) {
        throw "unexpected private app data created at $RoamingDir"
    }
    "residue           none"
    "smoke: all checks passed"
}
catch {
    $failed = $true
    "INSTALLER TEST FAILED: $($_.Exception.Message)"
}
finally {
    if ($installed -and (Test-Path -LiteralPath $InstallDir)) {
        $leftoverUninstaller = Join-Path $InstallDir "uninstall.exe"
        if (Test-Path -LiteralPath $leftoverUninstaller) {
            "cleanup           running leftover uninstaller /S"
            Start-Process -FilePath $leftoverUninstaller -ArgumentList "/S" -Wait -ErrorAction SilentlyContinue
        }
    }
}

if ($failed) { exit 1 }
