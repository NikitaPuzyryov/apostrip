# LSP UI acceptance: open the four native LSP UIs from the controller host,
# feed them from the APO microphone ring, sweep a real knob, and read the
# shared settings back.
#
#   .\scripts\check-lsp-uis.ps1
#   .\scripts\check-lsp-uis.ps1 -Seconds 20 -NoMouseProbe
#   .\scripts\check-lsp-uis.ps1 -Controller .\dist\apostrip-single\apostrip-controller.exe -NoBuild
#
# It runs elevated because it also reads the audiodg APO log. The mouse probe
# moves the real cursor over the compressor tile, so leave the machine alone
# while it runs (about 20 seconds). The pre-session settings are restored by the
# host at the end.

param(
    [int]$Seconds = 14,
    [string]$Controller = "",
    [switch]$NoBuild,
    [switch]$NoMouseProbe,
    [switch]$AllowRust,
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
    if ($NoBuild) { $arguments += "-NoBuild" }
    if ($NoMouseProbe) { $arguments += "-NoMouseProbe" }
    if ($AllowRust) { $arguments += "-AllowRust" }
    if ($Controller) { $arguments += @("-Controller", "`"$Controller`"") }
    $process = Start-Process powershell.exe -Verb RunAs -Wait -PassThru -ArgumentList $arguments
    exit $process.ExitCode
}

function Fail([string]$message) {
    Write-Host ""
    Write-Host "LSP UI CHECK FAILED: $message" -ForegroundColor Red
    exit 1
}

New-Item -ItemType Directory -Force (Join-Path $root "dist") | Out-Null
$transcript = Join-Path $root "dist\lsp-uis-check.out.txt"
try { Start-Transcript -Path $transcript -Force | Out-Null } catch { }

$controller = if ($Controller) {
    (Resolve-Path $Controller).Path
} else {
    Join-Path $root "target\debug\apostrip-controller.exe"
}
$stress = Join-Path $root "target\release\apo-stress.exe"
$uiLog = Join-Path $root "dist\lsp-uis-acceptance.txt"
$screenshot = Join-Path $root "dist\lsp-uis-acceptance.png"

$runtime = "C:\ProgramData\ApoStrip\lsp\current"
if (-not (Test-Path (Join-Path $runtime "lsp-plugins-lv2ui.dll"))) {
    Fail "the LSP runtime is not installed at $runtime"
}

$reg = Get-ItemProperty "HKLM:\SOFTWARE\ApoStrip" -ErrorAction SilentlyContinue
if (-not $reg -or -not $reg.InstalledDll -or -not (Test-Path $reg.InstalledDll)) {
    Fail "the ApoStrip APO is not installed"
}
$installed = $reg.InstalledDll
$lspApo = $false
try {
    $lspApo = [bool](Select-String -Path $installed -Pattern "lsp-plugins-lv2" -SimpleMatch -ErrorAction SilentlyContinue)
} catch { }
Write-Host "Installed APO: $installed (LSP DSP: $lspApo)"
if (-not $lspApo -and -not $AllowRust) {
    Fail "the installed APO is the Rust build; install the packaged LSP build (or pass -AllowRust)"
}

if (-not $NoBuild) {
    Write-Host "Building the controller and stress client..."
    & cargo build -q -p apostrip-controller
    if ($LASTEXITCODE -ne 0) { Fail "cargo build -p apostrip-controller failed with $LASTEXITCODE" }
    & cargo build -q --release -p apo-stress
    if ($LASTEXITCODE -ne 0) { Fail "cargo build -p apo-stress failed with $LASTEXITCODE" }
}
foreach ($file in @($controller, $stress)) {
    if (-not (Test-Path $file)) { Fail "$file is missing; build first" }
}

# A headless controller from a previous run would also write settings.
Get-Process apostrip-controller -ErrorAction SilentlyContinue | ForEach-Object {
    Write-Host "Closing a running controller (PID $($_.Id)) for a quiet test..."
    Stop-Process -Id $_.Id -Force
}
Start-Sleep -Milliseconds 600

$logPath = "C:\Windows\ServiceProfiles\LocalService\AppData\Local\Temp\ApoStrip\apo.log"
$offset = 0
if (Test-Path $logPath) { $offset = (Get-Item $logPath).Length }

# Keep a capture stream open so audiodg locks the APO and publishes the ring.
$trigger = @'
using System;
using System.Runtime.InteropServices;
using System.Threading;
public static class LspUiMic {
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
$capture = Start-Job -ScriptBlock {
    param($source, $milliseconds)
    Add-Type -TypeDefinition $source -Language CSharp
    [LspUiMic]::Run($milliseconds)
} -ArgumentList $trigger, (($Seconds + 12) * 1000)
Start-Sleep -Seconds 2

$arguments = @("--lsp-uis", "--seconds", $Seconds, "--log", $uiLog)
if (-not $NoMouseProbe) { $arguments += "--mouse-probe" }
$hostProcess = Start-Process -FilePath $controller -ArgumentList $arguments -PassThru

# Let the four windows paint once, then capture the live graphs.
Start-Sleep -Seconds 4
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
$bounds = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
$bitmap = New-Object System.Drawing.Bitmap $bounds.Width, $bounds.Height
$graphics = [System.Drawing.Graphics]::FromImage($bitmap)
$graphics.CopyFromScreen($bounds.Location, [System.Drawing.Point]::Empty, $bounds.Size)
$bitmap.Save($screenshot, [System.Drawing.Imaging.ImageFormat]::Png)
$graphics.Dispose()
$bitmap.Dispose()
Write-Host "Screenshot: $screenshot"

Write-Host "Reading the live APO meters while the UIs run..."
$stressOutput = & $stress --read-only --seconds 3 2>&1
$stressOutput | ForEach-Object { Write-Host "  $_" }

$hostProcess.WaitForExit()
Write-Host "Controller host exit: $($hostProcess.ExitCode)"
Stop-Job $capture -ErrorAction SilentlyContinue
Remove-Job $capture -Force -ErrorAction SilentlyContinue

if (-not (Test-Path $uiLog)) { Fail "the UI host log was not written" }
$uiText = Get-Content $uiLog -Raw
Write-Host ""
Write-Host "=== UI host report"
Get-Content $uiLog | Select-String -Pattern "endpoint:|shadow chain latency|UI .*HWND|host->UI|mouse probe: a native|UI -> shared|restored|HOST DONE" | ForEach-Object { Write-Host "  $($_.Line.Trim())" }

$report = [regex]::Match($uiText, "LSP UI HOST DONE: windows=(\d+) frames=(\d+) ui_writes=(\d+) atom_writes=(\d+) shared_updates=(\d+) external_updates=(\d+) latency=(\d+) mouse_probe_writes=(\d+)")
if (-not $report.Success) { Fail "no machine-readable host report in $uiLog" }
$windows = [int]$report.Groups[1].Value
$frames = [int]$report.Groups[2].Value
$writes = [int]$report.Groups[3].Value
$updates = [int]$report.Groups[5].Value
$latency = [int]$report.Groups[7].Value
$probeWrites = [int]$report.Groups[8].Value

if ($windows -ne 4) { Fail "expected 4 LSP UI windows, got $windows" }
if ($frames -lt 48000) { Fail "the shadow chain processed only $frames frames" }
# The shadow chain reports the real LSP latency: limiter lookahead plus the
# delay of the selected oversampling mode.
if ($latency -lt 64 -or $latency -gt 4096) { Fail "unexpected chain latency $latency samples" }
if (-not $NoMouseProbe -and $probeWrites -lt 1) { Fail "a real UI drag produced no port write" }
if (-not $NoMouseProbe -and $updates -lt 1) { Fail "the UI write did not reach the shared settings" }
if (-not $uiText.Contains("restored the pre-session shared settings")) {
    Fail "the host did not restore the pre-session settings"
}
if (-not ($stressOutput -match "heartbeat_changes=([1-9]\d*)")) {
    Fail "the APO did not publish live meters during the UI session"
}

# APO log: no fallback or panic in the segment this run appended.
$codes = @()
if (Test-Path $logPath) {
    $stream = [System.IO.File]::Open($logPath, [System.IO.FileMode]::Open, [System.IO.FileAccess]::Read, [System.IO.FileShare]::ReadWrite)
    try {
        $stream.Seek($offset, [System.IO.SeekOrigin]::Begin) | Out-Null
        $reader = New-Object System.IO.StreamReader($stream)
        $segment = $reader.ReadToEnd()
    } finally { $stream.Dispose() }
    $codes = @($segment -split "`r?`n" | Where-Object { $_ -match "^code=" })
}
$fallbacks = @($codes | Where-Object { $_ -match "^code=11 " })
$panics = @($codes | Where-Object { $_ -match "^code=5 " })
$active = @($codes | Where-Object { $_ -match "^code=10 " } | Select-Object -Last 1)
Write-Host ""
Write-Host "=== APO log since this run"
if ($codes.Count -eq 0) {
    Write-Host "  (no new APO log lines; audiodg may keep the previous stream)"
} else {
    $codes | Select-Object -Last 12 | ForEach-Object { Write-Host "  $_" }
}
if ($fallbacks.Count -gt 0) { Fail "LOG_LSP_FALLBACK appeared during the UI session" }
if ($panics.Count -gt 0) { Fail "the APO logged a panic during the UI session" }
if ($lspApo -and $active.Count -gt 0) {
    Write-Host "  LSP DSP ACTIVE during the UI session: $($active[0])"
} elseif ($lspApo) {
    Write-Host "  LSP APO installed; LOG_LSP_ACTIVE predates this segment (audiodg was already locked)."
}

Write-Host ""
Write-Host "LSP UI CHECK PASSED: 4 native UIs, $frames frames, $writes UI write(s), $updates shared update(s), latency $latency samples." -ForegroundColor Green
try { Stop-Transcript | Out-Null } catch { }
if ($Elevated -and -not $NoPause) {
    Read-Host "Press Enter to close" | Out-Null
}
exit 0
