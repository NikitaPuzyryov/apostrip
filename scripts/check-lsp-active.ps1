# Read-only installed-chain check: open a capture stream and prove the installed APO
# selects the LSP chain from the log segment produced by this run.
#
#   .\scripts\check-lsp-active.ps1
#
# Unlike check-lsp-dsp.ps1 this does not build or replace the APO; it
# verifies exactly what is installed. Run elevated (the audiodg log is
# ACL-protected).

param(
    [int]$Seconds = 3,
    [switch]$NoRestart,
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
    $arguments = @("-NoProfile", "-ExecutionPolicy", "Bypass", "-File", "`"$script`"", "-Elevated", "-Seconds", $Seconds, "-NoPause")
    if ($NoRestart) { $arguments += "-NoRestart" }
    $process = Start-Process powershell.exe -Verb RunAs -Wait -PassThru -ArgumentList $arguments
    exit $process.ExitCode
}

function Fail([string]$message) {
    Write-Host "LSP ACTIVE CHECK FAILED: $message" -ForegroundColor Red
    try { Stop-Transcript | Out-Null } catch { }
    exit 1
}

New-Item -ItemType Directory -Force (Join-Path $root "dist") | Out-Null
$transcript = Join-Path $root "dist\lsp-active-check.txt"
try { Start-Transcript -Path $transcript -Force | Out-Null } catch { }

$logPath = "C:\Windows\ServiceProfiles\LocalService\AppData\Local\Temp\ApoStrip\apo.log"
if (-not (Test-Path $logPath)) { Fail "the audiodg APO log does not exist; is the APO installed?" }

if (-not $NoRestart) {
    Write-Host "Restarting audio services for a fresh APO lock..."
    Stop-Service Audiosrv -Force -ErrorAction SilentlyContinue
    Start-Sleep -Milliseconds 400
    Get-Process audiodg -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
    Start-Sleep -Milliseconds 500
    # The APO may recreate/truncate its log when audiodg starts; rotate it so
    # the whole file is the segment produced by this run.
    if (Test-Path $logPath) {
        Move-Item $logPath "$logPath.previous" -Force -ErrorAction SilentlyContinue
    }
    Start-Service AudioEndpointBuilder -ErrorAction SilentlyContinue
    Start-Service Audiosrv -ErrorAction SilentlyContinue
    Start-Sleep -Milliseconds 1200
}

$offset = if ($NoRestart) { (Get-Item $logPath).Length } else { 0 }

$trigger = @'
using System;
using System.Runtime.InteropServices;
using System.Threading;
public static class LspActiveMic {
    [StructLayout(LayoutKind.Sequential)]
    public struct WAVEFORMATEX { public ushort wFormatTag; public ushort nChannels; public uint nSamplesPerSec; public uint nAvgBytesPerSec; public ushort nBlockAlign; public ushort wBitsPerSample; public ushort cbSize; }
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
$result = [LspActiveMic]::Run($Seconds * 1000)
Write-Host "capture: $result"
Start-Sleep -Milliseconds 700

$stream = [System.IO.File]::Open($logPath, [System.IO.FileMode]::Open, [System.IO.FileAccess]::Read, [System.IO.FileShare]::ReadWrite)
try {
    $stream.Seek($offset, [System.IO.SeekOrigin]::Begin) | Out-Null
    $reader = New-Object System.IO.StreamReader($stream)
    $segment = $reader.ReadToEnd()
} finally { $stream.Dispose() }

$codes = @($segment -split "`r?`n" | Where-Object { $_ -match "^code=" })
if ($codes.Count -eq 0) {
    Fail "audiodg wrote no APO code lines after the restart; the capture may not have reached the bound endpoint"
}
Write-Host "APO codes since the capture started:"
$codes | ForEach-Object { Write-Host "  $_" }

$fallback = @($codes | Where-Object { $_ -match "^code=11 " })
$panic = @($codes | Where-Object { $_ -match "^code=5 " })
$active = @($codes | Where-Object { $_ -match "^code=10 " } | Select-Object -Last 1)
if ($fallback.Count -gt 0) { Fail "LOG_LSP_FALLBACK appeared: $($fallback[0])" }
if ($panic.Count -gt 0) { Fail "the APO panicked: $($panic[0])" }
if ($active.Count -eq 0) {
    Fail "no LOG_LSP_ACTIVE; the installed APO is the Rust build or LSP did not instantiate"
}
if ($active[0] -notmatch "^code=10 arg=(\d+)") { Fail "unreadable latency line: $($active[0])" }
$latency = [int]$Matches[1]
# Base chain latency is the limiter lookahead; LSP oversampling modes add
# their filter delay, so only reject an implausible value.
if ($latency -lt 64 -or $latency -gt 4096) { Fail "unexpected latency $latency samples" }
Write-Host ""
Write-Host "LSP ACTIVE CHECK PASSED: installed APO runs the LSP chain at $latency samples." -ForegroundColor Green
try { Stop-Transcript | Out-Null } catch { }

if ($Elevated -and -not $NoPause) { Read-Host "Press Enter to close" | Out-Null }
exit 0
