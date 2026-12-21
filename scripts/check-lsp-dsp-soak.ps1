# LSP chain soak: live settings sweep + CPU while audiodg runs the LSP chain,
# then a device restart and (optionally) a 44.1 kHz endpoint-format round trip.
#
#   .\scripts\check-lsp-dsp-soak.ps1
#
# Elevated: it replaces the installed APO, changes the endpoint format briefly,
# and restores both.  The LSP runtime stays installed.

param(
    [int]$Seconds = 20,
    [int]$Hz = 60,
    [switch]$NoInstallRuntime,
    [switch]$NoRestore,
    [switch]$SkipRestart,
    [switch]$SkipSampleRate,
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
    $arguments = @("-NoProfile", "-ExecutionPolicy", "Bypass", "-File", "`"$script`"", "-Elevated", "-Seconds", $Seconds, "-Hz", $Hz)
    if ($NoInstallRuntime) { $arguments += "-NoInstallRuntime" }
    if ($NoRestore) { $arguments += "-NoRestore" }
    if ($SkipRestart) { $arguments += "-SkipRestart" }
    if ($SkipSampleRate) { $arguments += "-SkipSampleRate" }
    if ($NoPause) { $arguments += "-NoPause" }
    $p = Start-Process powershell.exe -Verb RunAs -Wait -PassThru -ArgumentList $arguments
    exit $p.ExitCode
}

function Fail([string]$message) {
    Write-Host ""
    Write-Host "LSP SOAK FAILED: $message" -ForegroundColor Red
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
$transcript = Join-Path $root "dist\lsp-dsp-soak.out.txt"
try { Start-Transcript -Path $transcript -Force | Out-Null } catch { }

$reg = Get-ItemProperty "HKLM:\SOFTWARE\ApoStrip" -ErrorAction SilentlyContinue
$installed = if ($reg -and $reg.InstalledDll) { $reg.InstalledDll } else { "C:\Program Files\ApoStrip\apostrip.dll" }
$endpoint = if ($reg -and $reg.InstalledEndpoint) { $reg.InstalledEndpoint } else { "" }
if (-not (Test-Path $installed)) { Fail "the ApoStrip APO is not installed (looked for $installed)" }

$apoDll = Join-Path $root "target\release\apostrip.dll"
$stress = Join-Path $root "target\release\apo-stress.exe"
$logPath = "C:\Windows\ServiceProfiles\LocalService\AppData\Local\Temp\ApoStrip\apo.log"
$backup = "$installed.probe-backup"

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

function Invoke-Capture([int]$milliseconds) {
    if (-not ("MicProbe" -as [type])) {
        Add-Type -TypeDefinition $captureSource -Language CSharp
    }
    [MicProbe]::Run($milliseconds)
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

function Lsp-Active([string]$text) {
    return [regex]::Match($text, 'code=10 arg=(\d+)')
}

$endpointBackup = $null
$endpointChanged = $false
$endpointKey = $null
$endpointValueName = "{f19f064d-082c-4e27-bc73-6882a1bb8e4c},0"
$exitCode = 0

try {
    $offset = Log-Offset
    if (-not $NoInstallRuntime) {
        Write-Host "Installing the LSP runtime..."
        & powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $PSScriptRoot "install-lsp-runtime.ps1") -Elevated -NoPause
        if ($LASTEXITCODE -ne 0) { Fail "runtime install failed with $LASTEXITCODE" }
    }

    Write-Host "Building the APO and stress client..."
    & cargo build --release -p apostrip-apo --features lsp-dsp
    if ($LASTEXITCODE -ne 0) { Fail "APO build failed" }
    & cargo build --release -p apo-stress
    if ($LASTEXITCODE -ne 0) { Fail "apo-stress build failed" }
    if (-not (Test-Path $apoDll)) { Fail "APO DLL not found" }

    Write-Host "Installing the LSP-enabled APO..."
    Stop-Audio
    Copy-Item $installed $backup -Force
    Copy-Item $apoDll $installed -Force
    Start-Audio
    Start-Sleep -Milliseconds 500

    $job = Start-Capture (($Seconds + 20) * 1000)
    Start-Sleep -Milliseconds 1500

    $audiodg = Get-Process audiodg -ErrorAction SilentlyContinue
    if (-not $audiodg) { Fail "audiodg is not running" }
    $cpu0 = $audiodg.TotalProcessorTime
    $wall = Get-Date
    Write-Host "Running live knob sweep for $Seconds s at $Hz Hz..."
    & $stress --seconds $Seconds --hz $Hz
    $stressExit = $LASTEXITCODE
    $elapsed = ((Get-Date) - $wall).TotalSeconds
    $audiodg.Refresh()
    $cpu = ($audiodg.TotalProcessorTime - $cpu0).TotalSeconds
    $oneCore = if ($elapsed -gt 0) { 100.0 * $cpu / $elapsed } else { 0 }
    $allCores = $oneCore / [Environment]::ProcessorCount
    Write-Host ("audiodg CPU: {0:N2} s over {1:N1} s wall = {2:N2}% of one core, {3:N3}% of all cores" -f $cpu, $elapsed, $oneCore, $allCores)

    Wait-Job $job -Timeout 20 | Out-Null
    Receive-Job $job | ForEach-Object { Write-Host "  capture: $_" }
    Remove-Job $job -Force

    if ($stressExit -ne 0) { $exitCode = 1 }
    $text = Read-NewLog $offset
    $active = Lsp-Active $text
    if ($active.Success) {
        Write-Host "LSP DSP ACTIVE during soak: latency $($active.Groups[1].Value) samples."
    } else {
        Write-Host "No LOG_LSP_ACTIVE during the soak." -ForegroundColor Red
        $text -split "`r?`n" | Select-Object -Last 20 | ForEach-Object { Write-Host "  $_" }
        $exitCode = 1
    }
    if ($text -match 'code=11') { Write-Host "FALLBACK DETECTED during soak." -ForegroundColor Red; $exitCode = 1 }
    if ($text -match 'code=5') { Write-Host "PANIC record detected during soak." -ForegroundColor Red; $exitCode = 1 }

    if (-not $SkipRestart) {
        Write-Host "Restarting Audiosrv and locking the APO again..."
        $restartOffset = Log-Offset
        Stop-Audio
        Start-Audio
        Start-Sleep -Milliseconds 500
        $restartCapture = Start-Capture 3000
        Start-Sleep -Milliseconds 3500
        Receive-Job $restartCapture | ForEach-Object { Write-Host "  capture: $_" }
        Remove-Job $restartCapture -Force
        $restartText = Read-NewLog $restartOffset
        $restartActive = Lsp-Active $restartText
        if ($restartActive.Success) {
            Write-Host "LSP DSP ACTIVE after Audiosrv restart: latency $($restartActive.Groups[1].Value) samples."
        } else {
            Write-Host "No LOG_LSP_ACTIVE after restart." -ForegroundColor Red
            $restartText -split "`r?`n" | Select-Object -Last 20 | ForEach-Object { Write-Host "  $_" }
            $exitCode = 1
        }
    }

    if (-not $SkipSampleRate -and $endpoint) {
        $endpointKey = "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Capture\$endpoint\Properties"
        if (Test-Path $endpointKey) {
            $blob = [byte[]](Get-ItemPropertyValue -Path $endpointKey -Name $endpointValueName -ErrorAction Stop)
            if ($blob.Length -ge 24) {
                # The property is an 8-byte header followed by WAVEFORMATEXTENSIBLE.
                $fmt = 8
                $tag = [BitConverter]::ToUInt16($blob, $fmt)
                $channels = [BitConverter]::ToUInt16($blob, $fmt + 2)
                $rate = [BitConverter]::ToUInt32($blob, $fmt + 4)
                $block = [BitConverter]::ToUInt16($blob, $fmt + 12)
                Write-Host "Endpoint format: tag=$tag channels=$channels rate=$rate block=$block"
                if (($tag -eq 0xFFFE -or $tag -eq 1) -and $rate -eq 48000 -and $block -gt 0) {
                    $new = [byte[]]$blob.Clone()
                    [BitConverter]::GetBytes([uint32]44100).CopyTo($new, $fmt + 4)
                    [BitConverter]::GetBytes([uint32](44100 * $block)).CopyTo($new, $fmt + 8)
                    Stop-Audio
                    try {
                        Set-ItemProperty -Path $endpointKey -Name $endpointValueName -Value $new -Type Binary -ErrorAction Stop
                        $endpointBackup = $blob
                        $endpointChanged = $true
                    } catch {
                        Write-Host "Endpoint format is ACL-protected; cannot change it automatically." -ForegroundColor Yellow
                        Write-Host "  Manual 44.1 kHz path: set the device format in Sound settings, then run check-lsp-dsp.ps1." -ForegroundColor Yellow
                        Write-Host "  Offline chain proof: cargo run -p lsp-ui-demo -- --probe --rate 44100" -ForegroundColor Yellow
                    }
                    Start-Audio
                    Start-Sleep -Milliseconds 700
                    if ($endpointChanged) {
                        $srOffset = Log-Offset
                        $srCapture = Start-Capture 3000
                        Start-Sleep -Milliseconds 3500
                        Receive-Job $srCapture | ForEach-Object { Write-Host "  capture: $_" }
                        Remove-Job $srCapture -Force
                        $srText = Read-NewLog $srOffset
                        $srActive = Lsp-Active $srText
                        if ($srActive.Success) {
                            Write-Host "LSP DSP ACTIVE at 44.1 kHz: latency $($srActive.Groups[1].Value) samples."
                        } else {
                            Write-Host "No LOG_LSP_ACTIVE at 44.1 kHz; see log." -ForegroundColor Yellow
                            $srText -split "`r?`n" | Select-Object -Last 15 | ForEach-Object { Write-Host "  $_" }
                        }
                    }
                }
            }
        } else {
            Write-Host "Endpoint format key not found; skipping sample-rate test." -ForegroundColor Yellow
        }
    }
}
finally {
    if ($endpointChanged -and $endpointBackup -and $endpointKey) {
        Write-Host "Restoring the endpoint format..."
        Stop-Audio
        try {
            Set-ItemProperty -Path $endpointKey -Name $endpointValueName -Value $endpointBackup -Type Binary -ErrorAction Stop
        } catch {
            Write-Host "Could not restore the endpoint format automatically: $($_.Exception.Message)" -ForegroundColor Red
            Write-Host "Restore the device format in Sound settings." -ForegroundColor Yellow
        }
        Start-Audio
    }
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

