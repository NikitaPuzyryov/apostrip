# Fallback proof: hide the LSP runtime, confirm LOG_LSP_FALLBACK and
# that the Rust processor still produces live meters.
#
#   .\scripts\check-lsp-dsp-fallback.ps1
#
# Elevated: swaps in the lsp-dsp APO, replaces the runtime current pointer with
# an invalid DLL, captures the fallback log record + meter readings, then
# restores both.  The real runtime and original APO are left untouched.

param(
    [int]$Seconds = 4,
    [switch]$NoBuild,
    [switch]$NoRestore,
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
    $arguments = @("-NoProfile", "-ExecutionPolicy", "Bypass", "-File", "`"$script`"", "-Elevated", "-Seconds", $Seconds)
    if ($NoBuild) { $arguments += "-NoBuild" }
    if ($NoRestore) { $arguments += "-NoRestore" }
    if ($NoPause) { $arguments += "-NoPause" }
    $p = Start-Process powershell.exe -Verb RunAs -Wait -PassThru -ArgumentList $arguments
    exit $p.ExitCode
}

function Fail([string]$message) {
    Write-Host ""
    Write-Host "LSP FALLBACK PROBE FAILED: $message" -ForegroundColor Red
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
$transcript = Join-Path $root "dist\lsp-dsp-fallback.out.txt"
try { Start-Transcript -Path $transcript -Force | Out-Null } catch { }

$reg = Get-ItemProperty "HKLM:\SOFTWARE\ApoStrip" -ErrorAction SilentlyContinue
$installed = if ($reg -and $reg.InstalledDll) { $reg.InstalledDll } else { "C:\Program Files\ApoStrip\apostrip.dll" }
if (-not (Test-Path $installed)) { Fail "the ApoStrip APO is not installed (looked for $installed)" }

$apoDll = Join-Path $root "target\release\apostrip.dll"
$stress = Join-Path $root "target\release\apo-stress.exe"
$logPath = "C:\Windows\ServiceProfiles\LocalService\AppData\Local\Temp\ApoStrip\apo.log"
$apoBackup = "$installed.probe-backup"
$current = "C:\ProgramData\ApoStrip\lsp\current"
$good = "$current.good"
$badDll = Join-Path $current "lsp-plugins-lv2.dll"

$captureSource = @'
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

function Start-Capture([int]$milliseconds) {
    Start-Job -ScriptBlock {
        param($source, $ms)
        Add-Type -TypeDefinition $source -Language CSharp
        [MicProbe]::Run($ms)
    } -ArgumentList $captureSource, $milliseconds
}

function Read-NewLog([long]$offset) {
    if (-not (Test-Path $logPath)) { return "" }
    $length = (Get-Item $logPath).Length
    if ($length -le $offset) { return "" }
    $stream = [System.IO.File]::Open($logPath, [System.IO.FileMode]::Open, [System.IO.FileAccess]::Read, [System.IO.FileShare]::ReadWrite)
    try {
        $stream.Seek($offset, [System.IO.SeekOrigin]::Begin) | Out-Null
        $reader = New-Object System.IO.StreamReader($stream)
        return $reader.ReadToEnd()
    } finally { $stream.Dispose() }
}

function Log-Offset {
    if (Test-Path $logPath) { return (Get-Item $logPath).Length }
    return 0
}

$exitCode = 0
$badRuntime = $false

try {
    $offset = Log-Offset
    if (-not $NoBuild) {
        Write-Host "Building the APO and stress client..."
        & cargo build --release -p apostrip-apo --features lsp-dsp
        if ($LASTEXITCODE -ne 0) { Fail "APO build failed" }
        & cargo build --release -p apo-stress
        if ($LASTEXITCODE -ne 0) { Fail "apo-stress build failed" }
    }
    if (-not (Test-Path $apoDll)) { Fail "APO DLL not found" }

    Write-Host "Installing the LSP-enabled APO..."
    Stop-Audio
    Copy-Item $installed $apoBackup -Force
    Copy-Item $apoDll $installed -Force

    Write-Host "Hiding the LSP runtime with an invalid current DLL..."
    if (Test-Path $current) {
        Rename-Item -Path $current -NewName "current.good"
    }
    New-Item -ItemType Directory -Force $current | Out-Null
    Set-Content -Path $badDll -Value "not a PE image" -Encoding ASCII
    $badRuntime = $true
    Start-Audio
    Start-Sleep -Milliseconds 500

    $job = Start-Capture (($Seconds + 5) * 1000)
    Start-Sleep -Milliseconds 1500
    Write-Host "Reading fallback meters for $Seconds s..."
    & $stress --read-only --seconds $Seconds --hz 20
    $stressExit = $LASTEXITCODE
    Wait-Job $job -Timeout 10 | Out-Null
    Receive-Job $job | ForEach-Object { Write-Host "  capture: $_" }
    Remove-Job $job -Force

    Start-Sleep -Milliseconds 500
    $text = Read-NewLog $offset
    $fallback = [regex]::Match($text, 'code=11 arg=(\d+)')
    if ($fallback.Success) {
        Write-Host "LOG_LSP_FALLBACK observed, code $($fallback.Groups[1].Value)."
    } else {
        Write-Host "No LOG_LSP_FALLBACK record." -ForegroundColor Red
        $text -split "`r?`n" | Select-Object -Last 20 | ForEach-Object { Write-Host "  $_" }
        $exitCode = 1
    }
    if ($text -match 'code=10') {
        Write-Host "Unexpected LOG_LSP_ACTIVE while the runtime was hidden." -ForegroundColor Red
        $exitCode = 1
    }
    if ($stressExit -ne 0) {
        Write-Host "The read-only meter client failed; the Rust fallback did not produce live meters." -ForegroundColor Red
        $exitCode = 1
    }
}
finally {
    if ($badRuntime) {
        Write-Host "Restoring the LSP runtime current pointer..."
        Stop-Audio
        if (Test-Path $current) { Remove-Item $current -Recurse -Force }
        if (Test-Path $good) {
            Rename-Item -Path $good -NewName "current"
        } else {
            $version = if (Test-Path "C:\ProgramData\ApoStrip\lsp\1.2.37") { "1.2.37" } else { $null }
            if ($version) {
                New-Item -ItemType Junction -Path $current -Target "C:\ProgramData\ApoStrip\lsp\$version" | Out-Null
            }
        }
        Start-Audio
    }
    if ($NoRestore) {
        Write-Host "Leaving the LSP-enabled APO installed (-NoRestore). Backup: $apoBackup"
    } elseif (Test-Path $apoBackup) {
        Write-Host "Restoring the original APO DLL..."
        Stop-Audio
        Copy-Item $apoBackup $installed -Force
        Remove-Item $apoBackup -Force
        Start-Audio
        Write-Host "Restored and restarted Audiosrv."
    }
    try { Stop-Transcript | Out-Null } catch { }
}

if ($Elevated -and -not $NoPause) {
    Read-Host "Press Enter to close" | Out-Null
}
exit $exitCode
