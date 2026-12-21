# Offline A/B path: Rust processor vs the LSP chain.
#
#   .\scripts\lsp-ab.ps1
#   .\scripts\lsp-ab.ps1 -Wav "samples\noise floor.wav" -Preset lsp
#   .\scripts\lsp-ab.ps1 -Solo limiter
#
# This wraps `lsp-ui-demo --ab`: it processes the same WAV through the Rust
# Processor and through the exact LSP chain + `apostrip_settings::to_lsp_ports`
# mapping used by the APO, writes dist\lsp-ab-rust.wav and dist\lsp-ab-lsp.wav,
# and prints latency, peak/RMS and aligned difference.

param(
    [string]$Wav = "samples\quick brown fox.wav",
    [ValidateSet("voice", "music", "lsp")]
    [string]$Preset = "voice",
    [ValidateSet("", "hpf", "gate", "compressor", "limiter")]
    [string]$Solo = "",
    [string]$Bundle = "dist\lsp\lv2\lsp-plugins.lv2"
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

$cargoArgs = @("run", "-q", "-p", "lsp-ui-demo", "--", "--ab", "--wav", $Wav, "--preset", $Preset, "--bundle", $Bundle)
if ($Solo) { $cargoArgs += @("--solo", $Solo) }
& cargo @cargoArgs
exit $LASTEXITCODE
