# Install the APO into one capture endpoint.
#
# Run from the repository root:  .\scripts\install.ps1 [-Endpoint <id>] [-Slot efx|sfx|mfx]
#
# The installer relaunches itself elevated.
# When dist\lsp exists the pinned LSP runtime is installed too; pass
# -NoLspRuntime to install the APO with the Rust fallback only.
param(
    [string]$Endpoint,
    [string]$Slot = "efx",
    [switch]$NoLspRuntime
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

$installer = "target\release\apostrip-installer.exe"
$dll = "target\release\apostrip.dll"
if (-not (Test-Path $installer)) {
    Write-Error "Build first: .\scripts\build.ps1"
}
if (-not (Test-Path $dll)) {
    Write-Error "Build first: .\scripts\build.ps1"
}

$cliArgs = @("install", "--dll", (Resolve-Path $dll), "--slot", $Slot)
if ($Endpoint) { $cliArgs += @("--endpoint", $Endpoint) }

$lspDir = "dist\lsp\lv2\lsp-plugins.lv2"
if (-not $NoLspRuntime -and (Test-Path (Join-Path $lspDir "lsp-plugins-lv2.dll"))) {
    $version = "1.2.37"
    $manifest = "dist\lsp\manifest.json"
    if (Test-Path $manifest) {
        try { $version = [string](Get-Content $manifest -Raw | ConvertFrom-Json).version } catch { }
    }
    $cliArgs += @("--lsp-dir", (Resolve-Path $lspDir), "--lsp-version", $version)
}

& (Resolve-Path $installer) @cliArgs
exit $LASTEXITCODE
