# Copy the audiodg APO log and report the code history (read requires elevation).
$ErrorActionPreference = "Continue"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root
Start-Transcript -Path (Join-Path $root "dist\apo-log-copy.txt") -Force | Out-Null
$log = "C:\Windows\ServiceProfiles\LocalService\AppData\Local\Temp\ApoStrip\apo.log"
$dest = Join-Path $root "dist\apo-log.txt"
if (Test-Path $log) {
    Copy-Item $log $dest -Force
    Write-Host "copied $((Get-Item $log).Length) bytes to $dest"
    Get-Content $dest | Where-Object { $_ -match '^code=' } | Select-Object -Last 20 | ForEach-Object { Write-Host $_ }
} else {
    Write-Host "no APO log"
}
Get-Service Audiosrv | Select-Object Name, Status | Format-Table -AutoSize
Stop-Transcript | Out-Null
