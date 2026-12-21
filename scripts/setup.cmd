@echo off
rem Double-clickable setup wrapper. setup.ps1 requests elevation itself.
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0setup.ps1" %*
if errorlevel 1 pause
