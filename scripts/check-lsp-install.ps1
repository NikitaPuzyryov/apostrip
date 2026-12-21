# Package acceptance: clean uninstall, then install the single-file controller
# with its embedded LSP APO and runtime, and prove the installed chain.
#
#   .\scripts\check-lsp-install.ps1 -Endpoint "{eeb11911-...}"
#
# It runs elevated and interrupts audio twice. The package is left installed;
# the endpoint is restored and rebound. The script rotates the APO log (the
# previous file is kept as apo.log.previous).

param(
    [string]$Endpoint,
    [string]$Slot = "efx",
    [switch]$SkipUninstall,
    [switch]$NoPause,
    [switch]$Elevated
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

$isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole(
    [Security.Principal.WindowsBuiltInRole]::Administrator)
if (-not $isAdmin -and -not $Elevated) {
    $script = $PSCommandPath
    if (-not $script) { $script = $MyInvocation.MyCommand.Path }
    $arguments = @("-NoProfile", "-ExecutionPolicy", "Bypass", "-File", "`"$script`"", "-Elevated", "-Slot", $Slot, "-NoPause")
    if ($Endpoint) { $arguments += @("-Endpoint", "`"$Endpoint`"") }
    if ($SkipUninstall) { $arguments += "-SkipUninstall" }
    $process = Start-Process powershell.exe -Verb RunAs -Wait -PassThru -ArgumentList $arguments
    exit $process.ExitCode
}

function Fail([string]$message) {
    Write-Host ""
    Write-Host "LSP INSTALL CHECK FAILED: $message" -ForegroundColor Red
    try { Stop-Transcript | Out-Null } catch { }
    exit 1
}

New-Item -ItemType Directory -Force (Join-Path $root "dist") | Out-Null
$transcript = Join-Path $root "dist\lsp-install-check.txt"
try { Start-Transcript -Path $transcript -Force | Out-Null } catch { }

$package = Join-Path $root "dist\apostrip-single\apostrip-controller.exe"
if (-not (Test-Path $package)) {
    Fail "the single-file package is missing: $package (run .\scripts\package.ps1)"
}
$packageSize = (Get-Item $package).Length
if ($packageSize -lt 20MB) {
    Fail "the package is only $([math]::Round($packageSize / 1MB, 1)) MiB; the LSP runtime was not embedded"
}
Write-Host "Package: $package ($([math]::Round($packageSize / 1MB, 1)) MiB)"

if (-not $Endpoint) {
    $Endpoint = (Get-ItemProperty "HKLM:\SOFTWARE\ApoStrip" -ErrorAction SilentlyContinue).InstalledEndpoint
}
if (-not $Endpoint) {
    Fail "pass the recording endpoint id with -Endpoint (see apostrip-installer list)"
}
Write-Host "Endpoint: $Endpoint, slot $Slot"

function Run-Package([string[]]$arguments, [string]$what) {
    $process = Start-Process -FilePath $package -ArgumentList $arguments -Wait -PassThru
    $log = "C:\ProgramData\ApoStrip\last-op.log"
    if (Test-Path $log) {
        Write-Host "=== $what log"
        Get-Content $log | ForEach-Object { Write-Host "  $_" }
    }
    if ($process.ExitCode -ne 0) {
        Fail "$what failed with exit code $($process.ExitCode)"
    }
}

if (-not $SkipUninstall) {
    Write-Host ""
    Write-Host "=== Uninstalling the current APO and runtime"
    Run-Package @("--uninstall", "--endpoint", $Endpoint) "uninstall"

    if (Test-Path "C:\Program Files\ApoStrip\apostrip.dll") { Fail "the APO DLL survived uninstall" }
    if (Test-Path "C:\ProgramData\ApoStrip\lsp") { Fail "the LSP runtime survived uninstall" }
    if (Get-ItemProperty "HKLM:\SOFTWARE\ApoStrip" -ErrorAction SilentlyContinue) {
        Fail "HKLM\SOFTWARE\ApoStrip survived uninstall"
    }
    if ((Get-Service Audiosrv).Status -ne "Running") {
        Fail "Audiosrv is not running after uninstall"
    }
    Write-Host "Uninstall clean: APO, runtime and registry removed; audio running."
} else {
    Write-Host "Skipping uninstall (-SkipUninstall)."
}

Write-Host ""
Write-Host "=== Installing from the single file alone"
Run-Package @("--install", "--endpoint", $Endpoint, "--slot", $Slot) "install"

$dll = "C:\Program Files\ApoStrip\apostrip.dll"
if (-not (Test-Path $dll)) { Fail "the APO DLL is missing after install" }
$isLsp = [bool](Select-String -Path $dll -Pattern "lsp-plugins-lv2" -SimpleMatch -ErrorAction SilentlyContinue)
if (-not $isLsp) { Fail "the installed APO does not contain the LSP chain" }

$current = "C:\ProgramData\ApoStrip\lsp\current\lsp-plugins-lv2.dll"
$ui = "C:\ProgramData\ApoStrip\lsp\current\lsp-plugins-lv2ui.dll"
if (-not (Test-Path $current)) { Fail "the installed LSP DSP DLL is missing" }
if (-not (Test-Path $ui)) { Fail "the installed LSP UI DLL is missing" }

$reg = Get-ItemProperty "HKLM:\SOFTWARE\ApoStrip" -ErrorAction SilentlyContinue
if (-not $reg) { Fail "HKLM\SOFTWARE\ApoStrip is missing after install" }
if ($reg.InstalledEndpoint -ne $Endpoint) { Fail "the endpoint was not bound" }
if (-not $reg.LspVersion) { Fail "LspVersion was not recorded" }
if (-not $reg.LspDll) { Fail "LspDll was not recorded" }
if ((Get-Service Audiosrv).Status -ne "Running") { Fail "Audiosrv is not running after install" }
Write-Host "Install clean: LSP APO, runtime $($reg.LspVersion), endpoint and audio present."

Write-Host ""
Write-Host "=== Running the installed-chain check"
& powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $PSScriptRoot "check-lsp-active.ps1") -Elevated -NoPause
if ($LASTEXITCODE -ne 0) { Fail "check-lsp-active.ps1 failed" }

Write-Host ""
Write-Host "=== Running the UI acceptance against the packaged controller"
& powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $PSScriptRoot "check-lsp-uis.ps1") -Elevated -NoPause -NoBuild -Controller $package
if ($LASTEXITCODE -ne 0) { Fail "check-lsp-uis.ps1 failed" }

Write-Host ""
Write-Host "LSP INSTALL CHECK PASSED: single-file install, LSP APO/runtime, active chain and native UIs." -ForegroundColor Green
try { Stop-Transcript | Out-Null } catch { }
if ($Elevated -and -not $NoPause) { Read-Host "Press Enter to close" | Out-Null }
exit 0
