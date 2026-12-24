# Install the pinned LSP LV2 runtime for the APO and controller.
#
#   .\scripts\install-lsp-runtime.ps1
#   .\scripts\install-lsp-runtime.ps1 -Bundle dist\lsp\lv2\lsp-plugins.lv2 -Version 1.2.38
#
# Copies the bundle to %ProgramData%\ApoStrip\lsp\<version>, points
# %ProgramData%\ApoStrip\lsp\current at it, and grants LOCAL SERVICE read access
# (audiodg runs as LOCAL SERVICE).

param(
    [string]$Bundle = "dist\lsp\lv2\lsp-plugins.lv2",
    [string]$Version = "1.2.38",
    [string]$Dest = "C:\ProgramData\ApoStrip\lsp",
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
    $arguments = @("-NoProfile", "-ExecutionPolicy", "Bypass", "-File", "`"$script`"", "-Elevated", "-Bundle", "`"$Bundle`"", "-Version", $Version, "-Dest", "`"$Dest`"")
    if ($NoPause) { $arguments += "-NoPause" }
    $process = Start-Process powershell.exe -Verb RunAs -Wait -PassThru -ArgumentList $arguments
    exit $process.ExitCode
}

$bundlePath = (Resolve-Path $Bundle -ErrorAction Stop).Path
$dsp = Join-Path $bundlePath "lsp-plugins-lv2.dll"
$ui = Join-Path $bundlePath "lsp-plugins-lv2ui.dll"
if (-not (Test-Path $dsp)) { throw "DSP DLL not found in $bundlePath" }

$versionDir = Join-Path $Dest $Version
New-Item -ItemType Directory -Force $versionDir | Out-Null
Write-Host "Copying $bundlePath -> $versionDir"
Copy-Item (Join-Path $bundlePath "*") $versionDir -Recurse -Force

# A directory junction makes the version switch atomic from the APO's point of
# view.  Fall back to a copy if junction creation is not permitted.
$current = Join-Path $Dest "current"
if (Test-Path $current) {
    # Remove the junction itself, never its target.
    & cmd.exe /c rmdir "$current" | Out-Null
}
try {
    New-Item -ItemType Junction -Path $current -Target $versionDir | Out-Null
} catch {
    New-Item -ItemType Directory -Force $current | Out-Null
    Copy-Item (Join-Path $versionDir "*") $current -Recurse -Force
}

# LOCAL SERVICE must be able to read the DLL; interactive users need it for the
# controller-side shadow UI.  Use well-known SIDs so localized group names do
# not break the ACL.
& icacls $Dest /grant "*S-1-5-19:(OI)(CI)RX" /T /Q | Out-Null
if ($LASTEXITCODE -ne 0) { throw "cannot grant LOCAL SERVICE read access to $Dest" }
& icacls $Dest /grant "*S-1-5-32-545:(OI)(CI)RX" /T /Q | Out-Null
if ($LASTEXITCODE -ne 0) { throw "cannot grant Users read access to $Dest" }

$stateKey = "HKLM:\SOFTWARE\ApoStrip"
if (-not (Test-Path $stateKey)) {
    New-Item -Path $stateKey -Force | Out-Null
}
Set-ItemProperty -Path $stateKey -Name "LspVersion" -Value $Version
Set-ItemProperty -Path $stateKey -Name "LspDll" -Value (Join-Path $current "lsp-plugins-lv2.dll")

Write-Host "LSP runtime $Version installed at $current"
Write-Host "  DSP: $(Join-Path $current 'lsp-plugins-lv2.dll')"
Write-Host "  UI:  $(Join-Path $current 'lsp-plugins-lv2ui.dll')"

if ($Elevated -and -not $NoPause) {
    Read-Host "Press Enter to close" | Out-Null
}
