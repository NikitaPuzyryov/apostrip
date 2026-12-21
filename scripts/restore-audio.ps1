# Emergency audio restore after a probe left Audiosrv stopped.
# Elevated; logs every step to dist\restore-audio.txt.
$ErrorActionPreference = "Continue"
$root = Split-Path -Parent $PSScriptRoot
New-Item -ItemType Directory -Force (Join-Path $root "dist") | Out-Null
$log = Join-Path $root "dist\restore-audio.txt"
Start-Transcript -Path $log -Force | Out-Null
Write-Host "restore-audio: start"

$installed = "C:\Program Files\ApoStrip\apostrip.dll"
$backup = "$installed.probe-backup"

try {
    Write-Host "Stopping Audiosrv..."
    Stop-Service Audiosrv -Force -ErrorAction Continue
    Start-Sleep -Milliseconds 800
} catch { Write-Host "Stop-Service: $($_.Exception.Message)" }
Get-Process audiodg -ErrorAction SilentlyContinue | ForEach-Object {
    Write-Host "Stopping audiodg $($_.Id)"
    Stop-Process -Id $_.Id -Force -ErrorAction Continue
}
Start-Sleep -Milliseconds 500

if (Test-Path $backup) {
    Write-Host "Restoring APO from $backup"
    Copy-Item $backup $installed -Force -ErrorAction Continue
    if (Test-Path $installed) {
        $b = (Get-FileHash $backup -Algorithm SHA256).Hash
        $i = (Get-FileHash $installed -Algorithm SHA256).Hash
        Write-Host "backup=$b installed=$i"
        if ($b -eq $i) { Remove-Item $backup -Force -ErrorAction Continue }
    }
} else {
    Write-Host "No APO backup found."
}

Write-Host "Starting AudioEndpointBuilder..."
Start-Service AudioEndpointBuilder -ErrorAction Continue
Write-Host "Starting Audiosrv..."
Start-Service Audiosrv -ErrorAction Continue
Start-Sleep -Seconds 1

Get-Service Audiosrv, AudioEndpointBuilder | Select-Object Name, Status, StartType | Format-Table -AutoSize
Get-Process audiodg -ErrorAction SilentlyContinue | Select-Object Id, StartTime | Format-Table -AutoSize
Write-Host "restore-audio: done"
Stop-Transcript | Out-Null
Read-Host "Press Enter to close" | Out-Null
