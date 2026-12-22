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
    New-Item -ItemType Directory -Force $out | Out-Null
    Copy-Item (Join-Path $root "target\release\apostrip.exe") $out -Force
    Copy-Item (Join-Path $root "THIRD_PARTY_NOTICES.md") $out -Force
    Copy-Item (Join-Path $root "KNOWN_LIMITATIONS.md") $out -Force
    Copy-Item (Join-Path $root "LICENSE") $out -Force
    Copy-Item (Join-Path $root "LICENSE.LESSER") $out -Force

    $readme = @"
ApoStrip (single file)
======================

This executable embeds:
  - apostrip.dll, with the LSP dynamics chain as the default DSP
  - the pinned LSP 1.2.38 LV2 runtime (DSP + UI DLLs and TTLs)

The APO falls back to the built-in Rust processor if the LSP runtime is
missing or LSP fails to instantiate; audio keeps working either way.

Run apostrip.exe without arguments and use Setup... to install, move
or uninstall. The controller elevates itself for those operations.

Headless install/uninstall (run from an elevated prompt):
  apostrip.exe --install --endpoint "{...}" --slot efx
  apostrip.exe --uninstall --endpoint "{...}"

The install copies the LSP runtime to
  C:\ProgramData\ApoStrip\lsp\<version>
and points ...\lsp\current at it. Uninstall removes it again unless
--keep-files is used.

Open the four native LSP windows with "Open LSP plugin UIs" in the controller.
The acceptance scripts in the source repository document the checks:
  check-lsp-install.ps1, check-lsp-active.ps1, check-lsp-uis.ps1

LSP is LGPL-3.0-or-later; see THIRD_PARTY_NOTICES.md, LICENSE and
LICENSE.LESSER. The pinned source archive and its SHA256 are recorded in the
repository and in the runtime manifest.
"@
    Set-Content -Path (Join-Path $out "README.txt") -Value $readme -Encoding ASCII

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
