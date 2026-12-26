# Build a single-file controller with the APO and LSP runtime embedded.
#
# Run from the repository root:  .\scripts\package.ps1
#
# The controller embeds the APO DLL and the pinned LSP runtime at compile time,
# so this script builds the APO, then builds the controller with both payloads.
param(
    [switch]$NoBuild
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

try {
    $env:APOSTRIP_APO_DLL = $null
    $env:APOSTRIP_LSP_DIR = $null
    $env:APOSTRIP_LSP_ARCHIVE = $null
    $env:APOSTRIP_LSP_VERSION = $null

    if (-not $NoBuild) {
        cargo build --release --locked -p apostrip-apo
        if ($LASTEXITCODE -ne 0) { throw "cargo build failed with $LASTEXITCODE" }
    }

    $dll = Join-Path $root "target\release\apostrip.dll"
    if (-not (Test-Path $dll)) { throw "APO DLL not found: $dll" }

    $lspDir = Join-Path $root "dist\lsp\lv2\lsp-plugins.lv2"
    if (-not (Test-Path (Join-Path $lspDir "lsp-plugins-lv2.dll"))) {
        throw "LSP runtime not found at $lspDir; run .\scripts\build-lsp.ps1 first"
    }
    $manifest = Join-Path $root "dist\lsp\manifest.json"
    $lspVersion = "1.2.38"
    if (Test-Path $manifest) {
        try {
            $parsed = Get-Content $manifest -Raw | ConvertFrom-Json
            if ($parsed.version) { $lspVersion = [string]$parsed.version }
        } catch {
            Write-Host "warning: cannot read $manifest; using $lspVersion" -ForegroundColor Yellow
        }
    }

    $env:APOSTRIP_APO_DLL = (Resolve-Path $dll).ProviderPath
    $env:APOSTRIP_LSP_DIR = (Resolve-Path $lspDir).ProviderPath
    $env:APOSTRIP_LSP_VERSION = $lspVersion

    # Cache the zstd-packed bundle next to the LSP runtime. build-lsp.ps1 and
    # CI's payload cache normally provide it; pack on demand for older trees.
    $payload = Join-Path $root "dist\lsp\payload.zst"
    $payloadFresh = $false
    if (Test-Path $payload) {
        $payloadTime = (Get-Item $payload).LastWriteTimeUtc
        $newest = Get-ChildItem $lspDir -Recurse -File |
            Sort-Object LastWriteTimeUtc -Descending | Select-Object -First 1
        $payloadFresh = $newest -and ($payloadTime -ge $newest.LastWriteTimeUtc)
    }
    if (-not $payloadFresh) {
        Write-Host "Packing compressed LSP payload..."
        Remove-Item $payload -Force -ErrorAction SilentlyContinue
        & cargo run -q --release --locked -p lsp-payload --bin lsp-pack -- $lspDir $payload
        if ($LASTEXITCODE -ne 0) { throw "lsp-pack failed with $LASTEXITCODE" }
    }
    $env:APOSTRIP_LSP_ARCHIVE = (Resolve-Path $payload).ProviderPath

    cargo build --release --locked -p apostrip-controller
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed with $LASTEXITCODE" }

    $out = Join-Path $root "dist\apostrip-single"
    if (Test-Path $out) {
        Remove-Item $out -Recurse -Force
    }
    New-Item -ItemType Directory -Force $out | Out-Null
    Copy-Item (Join-Path $root "target\release\apostrip.exe") $out -Force

    Write-Host ""
    Write-Host "Single-file build: $(Join-Path $out 'apostrip.exe')"
    Write-Host "Run it as a normal user; it elevates itself for install and uninstall."
}
catch {
    Write-Host ""
    Write-Host "PACKAGE FAILED: $_" -ForegroundColor Red
    exit 1
}
finally {
    # The payload paths are only needed for the controller build above.
    $env:APOSTRIP_APO_DLL = $null
    $env:APOSTRIP_LSP_DIR = $null
    $env:APOSTRIP_LSP_ARCHIVE = $null
    $env:APOSTRIP_LSP_VERSION = $null
}
