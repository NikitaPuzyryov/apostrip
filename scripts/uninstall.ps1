# Remove the APO and restore the endpoint's original FxProperties.
#
# Run from the repository root:  .\scripts\uninstall.ps1 [-Endpoint <id>]
param(
    [string]$Endpoint
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

$installer = "target\release\apostrip-installer.exe"
if (-not (Test-Path $installer)) {
    Write-Error "Build first: .\scripts\build.ps1"
}

$cliArgs = @("uninstall")
if ($Endpoint) { $cliArgs += @("--endpoint", $Endpoint) }

& (Resolve-Path $installer) @cliArgs
exit $LASTEXITCODE
