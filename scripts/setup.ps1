# One-command build, install and controller start.
#
# Usage from an ordinary PowerShell or from setup.cmd:
#   .\scripts\setup.ps1
#   .\scripts\setup.ps1 -Endpoint "{5626c10c-...}" -Slot efx
#   .\scripts\setup.ps1 -NoBuild -NoController
#
# The script relaunches itself elevated. The elevated window stays open until
# Enter is pressed so build/install output is readable.

param(
    [string]$Endpoint = "",
    [string]$Slot = "efx",
    [switch]$NoBuild,
    [switch]$NoController,
    [switch]$NoLspRuntime,
    [switch]$NoPause,
    [switch]$Elevated
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

$isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole(
    [Security.Principal.WindowsBuiltInRole]::Administrator)

if (-not $isAdmin -and -not $Elevated) {
    Write-Host "Administrator rights are required; opening an elevated setup window..."
    $arguments = @(
        "-NoProfile",
        "-ExecutionPolicy", "Bypass",
        "-File", $PSCommandPath,
        "-Elevated",
        "-Slot", $Slot
    )
    if ($Endpoint) { $arguments += @("-Endpoint", $Endpoint) }
    if ($NoBuild) { $arguments += "-NoBuild" }
    if ($NoController) { $arguments += "-NoController" }
    if ($NoLspRuntime) { $arguments += "-NoLspRuntime" }
    if ($NoPause) { $arguments += "-NoPause" }
    $process = Start-Process powershell.exe -Verb RunAs -Wait -PassThru -ArgumentList $arguments
    exit $process.ExitCode
}

try {
    if (-not $NoBuild) {
        Write-Host "=== building release ==="
        cargo build --workspace --release
        if ($LASTEXITCODE -ne 0) { throw "cargo build failed with $LASTEXITCODE" }
    }

    $dll = Join-Path $root "target\release\apostrip.dll"
    if (-not (Test-Path $dll)) { throw "APO DLL not found at $dll" }

    Write-Host "=== installing ==="
    $installArgs = @("install", "--dll", (Resolve-Path $dll), "--slot", $Slot)
    if ($Endpoint) { $installArgs += @("--endpoint", $Endpoint) }
    $lspDir = "dist\lsp\lv2\lsp-plugins.lv2"
    if (-not $NoLspRuntime -and (Test-Path (Join-Path $lspDir "lsp-plugins-lv2.dll"))) {
        $version = "1.2.37"
        $manifest = "dist\lsp\manifest.json"
        if (Test-Path $manifest) {
            try { $version = [string](Get-Content $manifest -Raw | ConvertFrom-Json).version } catch { }
        }
        $installArgs += @("--lsp-dir", (Resolve-Path $lspDir), "--lsp-version", $version)
    }
    & (Join-Path $root "target\release\apostrip-installer.exe") @installArgs
    if ($LASTEXITCODE -ne 0) { throw "installer failed with $LASTEXITCODE" }

    if (-not $NoController) {
        Write-Host "=== starting controller ==="
        Start-Process (Join-Path $root "target\release\apostrip-controller.exe")
    }

    Write-Host ""
    Write-Host "Setup complete."
}
catch {
    Write-Host ""
    Write-Host "SETUP FAILED: $_" -ForegroundColor Red
    if (-not $NoPause) { Read-Host "Press Enter to close" | Out-Null }
    exit 1
}

if ($Elevated -and -not $NoPause) {
    Read-Host "Press Enter to close" | Out-Null
}
