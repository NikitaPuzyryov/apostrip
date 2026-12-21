# LSP chain go/no-go: run the LSP chain inside the APO under audiodg.
#
#   .\scripts\check-lsp-dsp.ps1
#
# It installs the pinned LSP runtime, builds the APO with --features lsp-dsp,
# swaps it in, opens a capture stream, and reads the numeric APO log
# for LOG_LSP_ACTIVE (10, latency samples) or LOG_LSP_FALLBACK (11, error code).
# The original APO is restored afterwards; the LSP runtime stays installed.

param(
    [int]$TimeoutSeconds = 90,
    [switch]$NoBuild,
    [switch]$NoInstallRuntime,
    [switch]$NoRestore,
    [switch]$NoPause,
    [switch]$Elevated,
    [string]$Bundle = "dist\lsp\lv2\lsp-plugins.lv2",
    [string]$Version = "1.2.37"
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

$isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole(
    [Security.Principal.WindowsBuiltInRole]::Administrator)
if (-not $isAdmin -and -not $Elevated) {
    Write-Host "Administrator rights are required to replace the APO and read the audiodg log."
    $script = $PSCommandPath
    if (-not $script) { $script = $MyInvocation.MyCommand.Path }
    $arguments = @("-NoProfile", "-ExecutionPolicy", "Bypass", "-File", "`"$script`"", "-Elevated", "-TimeoutSeconds", $TimeoutSeconds)
    if ($NoBuild) { $arguments += "-NoBuild" }
    if ($NoInstallRuntime) { $arguments += "-NoInstallRuntime" }
    if ($NoRestore) { $arguments += "-NoRestore" }
    if ($NoPause) { $arguments += "-NoPause" }
    $process = Start-Process powershell.exe -Verb RunAs -Wait -PassThru -ArgumentList $arguments
    exit $process.ExitCode
}

function Fail([string]$message) {
    Write-Host ""
    Write-Host "LSP DSP PROBE FAILED: $message" -ForegroundColor Red
    exit 1
}

function Stop-Audio {
    Stop-Service Audiosrv -Force -ErrorAction SilentlyContinue
    Start-Sleep -Milliseconds 400
    Get-Process audiodg -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
    Start-Sleep -Milliseconds 400
}

function Start-Audio {
    Start-Service Audiosrv -ErrorAction SilentlyContinue
}

New-Item -ItemType Directory -Force (Join-Path $root "dist") | Out-Null
$transcript = Join-Path $root "dist\lsp-dsp.out.txt"
try { Start-Transcript -Path $transcript -Force | Out-Null } catch { }

$reg = Get-ItemProperty "HKLM:\SOFTWARE\ApoStrip" -ErrorAction SilentlyContinue
$installed = if ($reg -and $reg.InstalledDll) { $reg.InstalledDll } else { "C:\Program Files\ApoStrip\apostrip.dll" }
if (-not (Test-Path $installed)) {
    Fail "the ApoStrip APO is not installed (looked for $installed)"
}

$apoDll = Join-Path $root "target\release\apostrip.dll"
if (-not $NoBuild) {
    Write-Host "Building the APO with the lsp-dsp feature..."
    & cargo build --release -p apostrip-apo --features lsp-dsp
    if ($LASTEXITCODE -ne 0) { Fail "cargo build failed with $LASTEXITCODE" }
}
if (-not (Test-Path $apoDll)) { Fail "APO DLL not found: $apoDll" }

if (-not $NoInstallRuntime) {
    Write-Host "Installing the LSP runtime $Version..."
    & powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $PSScriptRoot "install-lsp-runtime.ps1") `
        -Elevated -NoPause -Bundle $Bundle -Version $Version
    if ($LASTEXITCODE -ne 0) { Fail "install-lsp-runtime.ps1 failed with $LASTEXITCODE" }
}

$logPath = "C:\Windows\ServiceProfiles\LocalService\AppData\Local\Temp\ApoStrip\apo.log"
$backup = "$installed.probe-backup"
$offset = 0
if (Test-Path $logPath) { $offset = (Get-Item $logPath).Length }

$exitCode = 0
try {
    Write-Host "Stopping Audiosrv so the APO DLL can be replaced..."
    Stop-Audio
    Write-Host "Backing up $installed -> $backup"
    Copy-Item $installed $backup -Force
    Write-Host "Installing the LSP-enabled APO..."
    Copy-Item $apoDll $installed -Force
    Start-Audio

    Write-Host "Opening a capture stream to make audiodg lock the APO..."
    $trigger = @'
using System;
using System.Runtime.InteropServices;
using System.Threading;
public static class MicProbe {
    [StructLayout(LayoutKind.Sequential)]
    public struct WAVEFORMATEX {
        public ushort wFormatTag; public ushort nChannels; public uint nSamplesPerSec;
        public uint nAvgBytesPerSec; public ushort nBlockAlign; public ushort wBitsPerSample; public ushort cbSize;
    }
    [DllImport("winmm.dll")] static extern int waveInOpen(out IntPtr hwi, int uDeviceID, ref WAVEFORMATEX fmt, IntPtr callback, IntPtr instance, int flags);
    [DllImport("winmm.dll")] static extern int waveInStart(IntPtr hwi);
    [DllImport("winmm.dll")] static extern int waveInReset(IntPtr hwi);
    [DllImport("winmm.dll")] static extern int waveInClose(IntPtr hwi);
    public static string Run(int milliseconds) {
        WAVEFORMATEX fmt = new WAVEFORMATEX();
        fmt.wFormatTag = 1; fmt.nChannels = 1; fmt.nSamplesPerSec = 16000;
        fmt.wBitsPerSample = 16; fmt.nBlockAlign = 2; fmt.nAvgBytesPerSec = 32000;
        IntPtr hwi;
        int r = waveInOpen(out hwi, -1, ref fmt, IntPtr.Zero, IntPtr.Zero, 0);
        if (r != 0) return "waveInOpen=" + r;
        try { r = waveInStart(hwi); if (r != 0) return "waveInStart=" + r; Thread.Sleep(milliseconds); }
        finally { waveInReset(hwi); waveInClose(hwi); }
        return "ok";
    }
}
'@
    Add-Type -TypeDefinition $trigger -Language CSharp
    $result = [MicProbe]::Run(3000)
    Write-Host "  capture trigger: $result"

    Write-Host "Waiting up to $TimeoutSeconds s for LOG_LSP_ACTIVE/FALLBACK..."
    $deadline = (Get-Date).AddSeconds($TimeoutSeconds)
    $active = $null
    $fallback = $null
    while ((Get-Date) -lt $deadline) {
        Start-Sleep -Milliseconds 500
        if (-not (Test-Path $logPath)) { continue }
        $length = (Get-Item $logPath).Length
        if ($length -le $offset) { continue }
        $stream = [System.IO.File]::Open($logPath, [System.IO.FileMode]::Open, [System.IO.FileAccess]::Read, [System.IO.FileShare]::ReadWrite)
        try {
            $stream.Seek($offset, [System.IO.SeekOrigin]::Begin) | Out-Null
            $reader = New-Object System.IO.StreamReader($stream)
            $text = $reader.ReadToEnd()
        } finally { $stream.Dispose() }
        foreach ($line in ($text -split "`r?`n")) {
            if ($line -match '^code=10 arg=(\d+)') { $active = $Matches[1] }
            elseif ($line -match '^code=11 arg=(\d+)') { $fallback = $Matches[1] }
        }
        if ($null -ne $active -or $null -ne $fallback) { break }
    }

    if ($null -ne $active) {
        Write-Host ""
        Write-Host "LSP DSP ACTIVE: audiodg is running the LSP chain, latency $active samples." -ForegroundColor Green
    } elseif ($null -ne $fallback) {
        Write-Host ""
        Write-Host "LSP DSP FALLBACK: the APO used the Rust processor (code $fallback)." -ForegroundColor Red
        if (Test-Path $logPath) { Get-Content $logPath -Tail 30 | ForEach-Object { Write-Host "  $_" } }
        $exitCode = 1
    } else {
        Write-Host ""
        Write-Host "LSP DSP PROBE TIMED OUT waiting for code=10/code=11 in $logPath" -ForegroundColor Yellow
        if (Test-Path $logPath) { Get-Content $logPath -Tail 30 | ForEach-Object { Write-Host "  $_" } }
        $exitCode = 1
    }
}
finally {
    if ($NoRestore) {
        Write-Host "Leaving the LSP-enabled APO installed (-NoRestore). Backup: $backup"
    } elseif (Test-Path $backup) {
        Write-Host "Restoring the original APO DLL..."
        Stop-Audio
        Copy-Item $backup $installed -Force
        Remove-Item $backup -Force
        Start-Audio
        Write-Host "Restored and restarted Audiosrv."
    }
    try { Stop-Transcript | Out-Null } catch { }
}

if ($Elevated -and -not $NoPause) {
    Read-Host "Press Enter to close" | Out-Null
}
exit $exitCode
