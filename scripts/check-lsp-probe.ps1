# LV2 probe go/no-go: prove that audiodg.exe can load the LSP LV2 DSP DLL.
#
# This replaces the installed ApoStrip APO with a build that only adds a
# LoadLibraryExW probe in LockForProcess, opens a capture stream, reads the
# numeric APO log, and restores the original DLL.
#
#   .\scripts\check-lsp-probe.ps1
#
# It self-elevates: the APO lives under Program Files and the log is owned by
# LOCAL SERVICE.  Expect a UAC prompt and a brief audio-service restart.

param(
    [int]$TimeoutSeconds = 90,
    [switch]$NoBuild,
    [switch]$NoRestore,
    [switch]$NoPause,
    [switch]$Elevated,
    [string]$LspDll = ""
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

$isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole(
    [Security.Principal.WindowsBuiltInRole]::Administrator)

if (-not $isAdmin -and -not $Elevated) {
    Write-Host "Administrator rights are required to replace the APO and read the audiodg log."
    Write-Host "Opening an elevated window..."
    $script = $PSCommandPath
    if (-not $script) { $script = $MyInvocation.MyCommand.Path }
    $arguments = @("-NoProfile", "-ExecutionPolicy", "Bypass", "-File", "`"$script`"", "-Elevated", "-TimeoutSeconds", $TimeoutSeconds)
    if ($NoPause) { $arguments += "-NoPause" }
    if ($NoBuild) { $arguments += "-NoBuild" }
    if ($NoRestore) { $arguments += "-NoRestore" }
    if ($LspDll) { $arguments += @("-LspDll", "`"$LspDll`"") }
    try {
        $process = Start-Process powershell.exe -Verb RunAs -Wait -PassThru -ArgumentList $arguments
    }
    catch {
        Write-Host "Elevation was cancelled; no probe was run." -ForegroundColor Yellow
        exit 1
    }
    exit $process.ExitCode
}

function Fail([string]$message) {
    Write-Host ""
    Write-Host "LSP PROBE FAILED: $message" -ForegroundColor Red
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

$reg = Get-ItemProperty "HKLM:\SOFTWARE\ApoStrip" -ErrorAction SilentlyContinue
$installed = if ($reg -and $reg.InstalledDll) { $reg.InstalledDll } else { "C:\Program Files\ApoStrip\apostrip.dll" }
if (-not (Test-Path $installed)) {
    Fail "the ApoStrip APO is not installed (looked for $installed)"
}

New-Item -ItemType Directory -Force (Join-Path $root "dist") | Out-Null
$transcript = Join-Path $root "dist\lsp-probe.out.txt"
try { Start-Transcript -Path $transcript -Force | Out-Null } catch { }

$apoDll = Join-Path $root "target\release\apostrip.dll"
if (-not $NoBuild) {
    Write-Host "Building the APO with the lsp-probe feature..."
    & cargo build --release -p apostrip-apo --features lsp-probe
    if ($LASTEXITCODE -ne 0) { Fail "cargo build failed with $LASTEXITCODE" }
}
if (-not (Test-Path $apoDll)) {
    Fail "probe DLL not found: $apoDll"
}

$logPath = "C:\Windows\ServiceProfiles\LocalService\AppData\Local\Temp\ApoStrip\apo.log"
$backup = "$installed.probe-backup"
$lspDir = "C:\ProgramData\ApoStrip\lsp\current"
$lspInstalled = Join-Path $lspDir "lsp-plugins-lv2.dll"
$lspBackup = "$lspInstalled.probe-backup"
$lspCopied = $false
if (Test-Path $backup) {
    Write-Host "Found a stale probe backup; restoring the original APO DLL first..."
    Stop-Audio
    Copy-Item $backup $installed -Force
    Remove-Item $backup -Force
    Start-Audio
}

$offset = 0
if (Test-Path $logPath) {
    $offset = (Get-Item $logPath).Length
}

$exitCode = 0
try {
    Write-Host "Stopping Audiosrv so the APO DLL can be replaced..."
    Stop-Audio
    Write-Host "Backing up $installed -> $backup"
    Copy-Item $installed $backup -Force
    Write-Host "Installing the probe build..."
    Copy-Item $apoDll $installed -Force
    if ($LspDll) {
        if (-not (Test-Path $LspDll)) { Fail "LSP DLL not found: $LspDll" }
        New-Item -ItemType Directory -Force $lspDir | Out-Null
        if (Test-Path $lspInstalled) {
            Copy-Item $lspInstalled $lspBackup -Force
        }
        Copy-Item $LspDll $lspInstalled -Force
        $lspCopied = $true
        Write-Host "Probing the LSP DLL at $lspInstalled"
    }
    Start-Audio

    Write-Host "Audiosrv restarted; audiodg will load the probe APO on the next stream."

    Write-Host "Opening a capture stream to make audiodg lock the APO..."
    $trigger = @'
using System;
using System.Runtime.InteropServices;
using System.Threading;
public static class MicProbe {
    [StructLayout(LayoutKind.Sequential)]
    public struct WAVEFORMATEX {
        public ushort wFormatTag;
        public ushort nChannels;
        public uint nSamplesPerSec;
        public uint nAvgBytesPerSec;
        public ushort nBlockAlign;
        public ushort wBitsPerSample;
        public ushort cbSize;
    }
    [DllImport("winmm.dll")] static extern int waveInOpen(out IntPtr hwi, int uDeviceID, ref WAVEFORMATEX fmt, IntPtr callback, IntPtr instance, int flags);
    [DllImport("winmm.dll")] static extern int waveInStart(IntPtr hwi);
    [DllImport("winmm.dll")] static extern int waveInReset(IntPtr hwi);
    [DllImport("winmm.dll")] static extern int waveInClose(IntPtr hwi);
    public static string Run(int milliseconds) {
        WAVEFORMATEX fmt = new WAVEFORMATEX();
        fmt.wFormatTag = 1;
        fmt.nChannels = 1;
        fmt.nSamplesPerSec = 16000;
        fmt.wBitsPerSample = 16;
        fmt.nBlockAlign = 2;
        fmt.nAvgBytesPerSec = 32000;
        IntPtr hwi;
        int r = waveInOpen(out hwi, -1, ref fmt, IntPtr.Zero, IntPtr.Zero, 0);
        if (r != 0) return "waveInOpen=" + r;
        try {
            r = waveInStart(hwi);
            if (r != 0) return "waveInStart=" + r;
            Thread.Sleep(milliseconds);
        } finally {
            waveInReset(hwi);
            waveInClose(hwi);
        }
        return "ok";
    }
}
'@
    Add-Type -TypeDefinition $trigger -Language CSharp
    $result = [MicProbe]::Run(3000)
    Write-Host "  capture trigger: $result"

    Write-Host "Waiting up to $TimeoutSeconds s for the APO log..."
    $deadline = (Get-Date).AddSeconds($TimeoutSeconds)
    $ok = $false
    $failure = $null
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
        }
        finally {
            $stream.Dispose()
        }
        foreach ($line in ($text -split "`r?`n")) {
            if ($line -match '^code=8 arg=(\d+)') {
                $ok = $true
                $count = $Matches[1]
            } elseif ($line -match '^code=9 arg=(\d+)') {
                $failure = $Matches[1]
            }
        }
        if ($ok -or $failure) { break }
    }

    if ($ok) {
        Write-Host ""
        Write-Host "LSP PROBE OK: audiodg loaded the LSP DSP DLL ($count descriptors)." -ForegroundColor Green
    } elseif ($failure) {
        Write-Host ""
        Write-Host "LSP PROBE FAILED: audiodg could not load the LSP DLL (code $failure)." -ForegroundColor Red
        Write-Host "See the APO log: $logPath"
        if (Test-Path $logPath) {
            Get-Content $logPath -Tail 30 | ForEach-Object { Write-Host "  $_" }
        }
        $exitCode = 1
    } else {
        Write-Host ""
        Write-Host "LSP PROBE TIMED OUT waiting for code=8/code=9 in $logPath" -ForegroundColor Yellow
        if (Test-Path $logPath) {
            Write-Host "Last log lines:"
            Get-Content $logPath -Tail 30 | ForEach-Object { Write-Host "  $_" }
        }
        $exitCode = 1
    }
}
finally {
    if ($NoRestore) {
        Write-Host "Leaving the probe DLL installed (-NoRestore). Backup: $backup"
    } elseif (Test-Path $backup) {
        Write-Host "Restoring the original APO DLL..."
        Stop-Audio
        Copy-Item $backup $installed -Force
        Remove-Item $backup -Force
        if ($lspCopied) {
            Remove-Item $lspInstalled -Force -ErrorAction SilentlyContinue
            if (Test-Path $lspBackup) {
                Move-Item $lspBackup $lspInstalled -Force
            }
        }
        Start-Audio
        Write-Host "Restored and restarted Audiosrv."
    }
    try { Stop-Transcript | Out-Null } catch { }
}

if ($Elevated -and -not $NoPause) {
    Read-Host "Press Enter to close" | Out-Null
}
exit $exitCode

