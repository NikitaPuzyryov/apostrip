# Verify a built LSP runtime bundle is self-contained and loadable with a
# restricted DLL search path (no MSYS2 toolchain directory on PATH).
#
#   .\scripts\check-lsp-bundle.ps1
#   .\scripts\check-lsp-bundle.ps1 -Bundle dist\lsp\lv2\lsp-plugins.lv2

param(
    [string]$Bundle = "dist\lsp\lv2\lsp-plugins.lv2",
    [string]$Manifest = "dist\lsp\manifest.json"
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

function Fail([string]$message) {
    throw "LSP BUNDLE CHECK FAILED: $message"
}

$bundlePath = (Resolve-Path $Bundle -ErrorAction Stop).Path
$dsp = Join-Path $bundlePath "lsp-plugins-lv2.dll"
$ui = Join-Path $bundlePath "lsp-plugins-lv2ui.dll"
foreach ($file in @($dsp, $ui, (Join-Path $bundlePath "manifest.ttl"))) {
    if (-not (Test-Path -LiteralPath $file)) {
        Fail "missing $(Split-Path -Leaf $file) in $bundlePath"
    }
}

$manifestPath = (Resolve-Path $Manifest -ErrorAction Stop).Path
$manifestDir = Split-Path -Parent $manifestPath
$manifestJson = Get-Content -LiteralPath $manifestPath -Raw | ConvertFrom-Json
$names = @($manifestJson.files.PSObject.Properties | ForEach-Object { $_.Name })
foreach ($required in @(
        "lv2/lsp-plugins.lv2/lsp-plugins-lv2.dll",
        "lv2/lsp-plugins.lv2/lsp-plugins-lv2ui.dll")) {
    if ($names -notcontains $required) {
        Fail "manifest does not list $required"
    }
}
foreach ($prop in $manifestJson.files.PSObject.Properties) {
    $path = Join-Path $manifestDir $prop.Name
    if (-not (Test-Path -LiteralPath $path)) {
        Fail "manifest file is missing: $($prop.Name)"
    }
    $actual = (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLower()
    if ($actual -ne ([string]$prop.Value).ToLower()) {
        Fail "SHA256 mismatch for $($prop.Name)"
    }
}

if (-not ("ApoStripBundleLoad" -as [type])) {
    Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class ApoStripBundleLoad {
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern IntPtr LoadLibraryExW(string path, IntPtr file, uint flags);
    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool FreeLibrary(IntPtr module);
    public static int TryLoad(string path) {
        const uint flags = 0x00000100 | 0x00000800; // DLL_LOAD_DIR | SYSTEM32
        IntPtr module = LoadLibraryExW(path, IntPtr.Zero, flags);
        if (module == IntPtr.Zero) return Marshal.GetLastWin32Error();
        FreeLibrary(module);
        return 0;
    }
}
'@
}

$oldPath = $env:PATH
$env:PATH = "$env:SystemRoot\System32;$env:SystemRoot"
try {
    foreach ($dll in @($dsp, $ui)) {
        $errorCode = [ApoStripBundleLoad]::TryLoad($dll)
        if ($errorCode -ne 0) {
            Fail "LoadLibraryExW failed for $(Split-Path -Leaf $dll) (Win32 error $errorCode)"
        }
        Write-Host "Loaded $(Split-Path -Leaf $dll) with restricted DLL search."
    }
}
finally {
    $env:PATH = $oldPath
}
