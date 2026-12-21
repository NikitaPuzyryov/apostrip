# Build every binary in release mode.
#
# Run from the repository root:  .\scripts\build.ps1
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

cargo build --workspace --release
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

Write-Host ""
Write-Host "Artifacts:"
Get-ChildItem target\release\apostrip.dll,
              target\release\apostrip-controller.exe,
              target\release\apostrip-installer.exe,
              target\release\wavproc.exe |
    Select-Object Name, Length
