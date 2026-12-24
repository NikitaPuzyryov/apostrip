# Fetch and build the LSP LV2 DSP and UI DLLs used by ApoStrip.
#
#   .\scripts\build-lsp.ps1
#   .\scripts\build-lsp.ps1 -Version 1.2.38 -Force
#   .\scripts\build-lsp.ps1 -SourceDir C:\Users\me\src\lsp-plugins
#
# Output:
#   dist\lsp\lv2\lsp-plugins.lv2\   DSP DLL, UI DLL and TTLs
#   dist\lsp\manifest.json          version + SHA256 of each DLL
#   lsp-meta\src\generated.rs       regenerated port table
#
# Requirements (the same toolchain the LSP README lists):
#   * MSYS2 UCRT64 (preferred) or MINGW64 GCC at C:\msys64\{ucrt64,mingw64}
#   * GNU Make and bash under MSYS2
#   * PHP at C:\php\php.exe, PHPROOT, or on PATH (or pass -Php)
#
# The script does not need elevation; it builds into
# %LOCALAPPDATA%\ApoStrip\build\lsp\<version> (or -CacheRoot) and copies the
# artifacts to dist.

param(
    [string]$Version = "1.2.38",
    [int]$Jobs = 0,
    [switch]$Force,
    [switch]$CheckPorts,
    [string]$SourceDir,
    [string]$Dest = "dist\lsp",
    [string]$Msys = "C:\msys64",
    [string]$Php = "C:\php\php.exe",
    [string]$CacheRoot = ""
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

# Pinned source archives.  Update these deliberately when bumping LSP.
$Pinned = @{
    "1.2.38" = "85f1e6784b3f417551723f92eb03a0f8f3e697f990c8ca93bf9a0427bbe3b22c"
}
$SourceUrl = "https://github.com/lsp-plugins/lsp-plugins/releases/download/$Version/lsp-plugins-src-$Version.tar.gz"

function Fail([string]$message) {
    Write-Host ""
    Write-Host "BUILD-LSP FAILED: $message" -ForegroundColor Red
    exit 1
}

function Require-Path([string]$path, [string]$what, [string]$hint) {
    if (-not (Test-Path $path)) {
        Fail "$what not found at $path`n$hint"
    }
    return (Resolve-Path $path).Path
}

function Invoke-Bash([string]$command, [string]$log) {
    $previous = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    # A login shell (-l) resets PATH and loses Git for Windows; a plain -c
    # keeps the PATH assembled above (Git, MinGW, MSYS2).  Out-Host keeps the
    # build output off this function's return value, which must be only the
    # exit code.
    & $bash -c $command 2>&1 | Tee-Object -FilePath $log | Out-Host
    $code = $LASTEXITCODE
    $ErrorActionPreference = $previous
    return $code
}

if ($Jobs -le 0) {
    $Jobs = [Math]::Max(1, [Environment]::ProcessorCount)
}

$msys = Require-Path $Msys "MSYS2" "Install MSYS2 and the mingw-w64 toolchain, or pass -Msys."
$bash = Require-Path (Join-Path $msys "usr\bin\bash.exe") "MSYS2 bash" "Install MSYS2."
$cygpath = Require-Path (Join-Path $msys "usr\bin\cygpath.exe") "MSYS2 cygpath" "Install MSYS2."
$toolchain = @("ucrt64", "mingw64") |
    Where-Object { Test-Path (Join-Path $msys "$_\bin\x86_64-w64-mingw32-g++.exe") } |
    Select-Object -First 1
if (-not $toolchain) {
    Fail "MSYS2 UCRT64 or MINGW64 GCC not found under $msys`nInstall mingw-w64-ucrt-x86_64-gcc (or mingw-w64-x86_64-gcc)."
}
$toolchainBin = Join-Path $msys "$toolchain\bin"
$pkgPrefix = if ($toolchain -eq "ucrt64") { "ucrt" } else { "mingw64" }
$gxx = Require-Path (Join-Path $toolchainBin "x86_64-w64-mingw32-g++.exe") "MinGW-w64 g++" "pacman -S mingw-w64-$pkgPrefix-x86_64-gcc."
$make = Join-Path $toolchainBin "mingw32-make.exe"
if (-not (Test-Path $make)) {
    $make = Join-Path $msys "usr\bin\make.exe"
}
if (-not (Test-Path $make)) {
    Fail "GNU Make not found under $msys`nInstall mingw-w64-$pkgPrefix-x86_64-make (mingw32-make) or make."
}
$make = (Resolve-Path $make).Path
function Resolve-ToolchainTool([string]$what, [string]$hint, [string[]]$names) {
    foreach ($name in $names) {
        $candidate = Join-Path $toolchainBin $name
        if (Test-Path $candidate) { return (Resolve-Path $candidate).Path }
    }
    Fail "$what not found under $toolchainBin`n$hint"
}
$strip = Resolve-ToolchainTool "MinGW strip" "pacman -S mingw-w64-$pkgPrefix-x86_64-binutils." @("x86_64-w64-mingw32-strip.exe", "strip.exe")
$gccAr = Resolve-ToolchainTool "MinGW gcc-ar" "pacman -S mingw-w64-$pkgPrefix-x86_64-gcc." @("x86_64-w64-mingw32-gcc-ar.exe", "gcc-ar.exe")
$arTool = [System.IO.Path]::GetFileNameWithoutExtension($gccAr)
function Enable-LspOptimizations([string]$tree) {
    # LSP's makefiles hard-code -O2. Patch every module's make/tools.mk (the
    # root and all fetched submodules) before configure so the generated
    # .config.mk carries -O3 everywhere.  LTO is deliberately not enabled:
    # MSYS2 GCC 16.2's LTO crashes while linking LSP 1.2.38 (zstd decoder ICE
    # in lto1 on Windows, segfault under Wine).
    $files = @(Get-ChildItem -LiteralPath $tree -Filter "tools.mk" -Recurse -File -ErrorAction SilentlyContinue |
        Where-Object { $_.Directory.Name -eq "make" })
    if ($files.Count -eq 0) { Fail "no LSP make/tools.mk found under $tree" }
    foreach ($file in $files) {
        $text = [System.IO.File]::ReadAllText($file.FullName)
        $updated = $text
        $updated = [regex]::Replace($updated, '(?m)^([ \t]*NOARCH_CFLAGS[ \t]*\+=)[ \t]*-O[23](?:[ \t]+-flto(?:[ \t]+-ffat-lto-objects)?)?([ \t]*\r?)$', '$1 -O3$2')
        $updated = [regex]::Replace($updated, '(?m)^([ \t]*NOARCH_CXXFLAGS[ \t]*\+=)[ \t]*-O[23](?:[ \t]+-flto(?:[ \t]+-ffat-lto-objects)?)?([ \t]*\r?)$', '$1 -O3$2')
        $updated = [regex]::Replace($updated, '(?m)^([ \t]*FLAG_GC_SECTIONS[ \t]*:=[ \t]*-Wl,--gc-sections)(?:[ \t]+-flto)?([ \t]*\r?)$', '$1$2')
        $updated = [regex]::Replace($updated, '(?m)^([ \t]*(?:HOST_)?EXE_FLAGS[ \t]*:=[ \t]*\$\((?:HOST_)?ARCHITECTURE_CFLAGS\)[ \t]*\$\(NOARCH_EXE_FLAGS\))[ \t]+-fno-lto([ \t]*\r?)$', '$1$2')
        $hasCompile = ($updated -match '(?m)^[ \t]*NOARCH_CFLAGS[ \t]*\+=.*-O3') -and
                      ($updated -match '(?m)^[ \t]*NOARCH_CXXFLAGS[ \t]*\+=.*-O3')
        if (-not $hasCompile) {
            Fail "could not enable -O3 in $($file.FullName)"
        }
        if ($updated -ne $text) {
            [System.IO.File]::WriteAllText($file.FullName, $updated)
        }
    }
    Write-Host "Enabled -O3 in $($files.Count) LSP makefiles."

    $mkFiles = @(Get-ChildItem -LiteralPath $tree -Filter "modules.mk" -Recurse -File -ErrorAction SilentlyContinue)
    $patched = 0
    foreach ($file in $mkFiles) {
        $text = [System.IO.File]::ReadAllText($file.FullName)
        if ($text -match 'LIBPTHREAD_LDFLAGS[ \t]*:=[^\r\n]*-lwinpthread') {
            $patched++
            continue
        }
        $updated = [regex]::Replace(
            $text,
            '(?m)^([ \t]*LIBPTHREAD_LDFLAGS[ \t]*:=[ \t]*)-lpthread([ \t]*\r?)$',
            '$1-Wl,-Bstatic,--whole-archive -lwinpthread -Wl,--no-whole-archive,-Bdynamic$2')
        if ($updated -ne $text) {
            [System.IO.File]::WriteAllText($file.FullName, $updated)
            $patched++
        }
    }
    if ($patched -eq 0) { Fail "no LSP modules.mk with LIBPTHREAD_LDFLAGS found under $tree" }
    Write-Host "Linked winpthreads statically in $patched LSP modules.mk file(s)."
}
if (-not (Test-Path $Php)) {
    $phpCandidates = @()
    $phpOnPath = Get-Command php.exe -ErrorAction SilentlyContinue
    if ($phpOnPath) { $phpCandidates += $phpOnPath.Source }
    if ($env:PHPROOT) { $phpCandidates += (Join-Path $env:PHPROOT "php.exe") }
    $phpCandidates += @("C:\tools\php\php.exe", "C:\php\php.exe")
    foreach ($candidate in $phpCandidates) {
        if (Test-Path $candidate) { $Php = $candidate; break }
    }
}
$php = Require-Path $Php "PHP" "Install PHP x64 and pass -Php, or put php.exe on PATH."

$gitCmd = "C:\Program Files\Git\cmd"
if (-not (Test-Path (Join-Path $gitCmd "git.exe"))) {
    $git = Get-Command git.exe -ErrorAction SilentlyContinue
    if ($git) {
        $gitCmd = Split-Path -Parent $git.Source
    } else {
        $gitCmd = $null
    }
}
if (-not $gitCmd) {
    Fail "Git not found.  LSP's source tarball does not include its submodules; `ninstall Git for Windows or add git.exe to PATH."
}

# Git for Windows supplies `git`; MSYS2 supplies the compiler and make.  Put
# both on PATH for the bash invocations.
$env:PATH = "$gitCmd;$toolchainBin;$($msys)\usr\bin;$env:PATH"

if (-not $CacheRoot) {
    $CacheRoot = Join-Path $env:LOCALAPPDATA "ApoStrip\build\lsp"
}
$cacheDir = Join-Path $CacheRoot $Version
$tarPath = Join-Path $cacheDir "lsp-plugins-src-$Version.tar.gz"
$prefix = Join-Path $cacheDir "INSTALL"
$logPath = Join-Path $cacheDir ("build-" + (Get-Date -Format "yyyyMMdd-HHmmss") + ".log")

New-Item -ItemType Directory -Force $cacheDir | Out-Null
New-Item -ItemType Directory -Force (Join-Path $root $Dest) | Out-Null

if ($SourceDir) {
    $src = Require-Path $SourceDir "LSP source directory" "Pass a directory containing the LSP Makefile."
    if (-not (Test-Path (Join-Path $src "Makefile"))) {
        Fail "$src does not look like an LSP source tree (no Makefile)."
    }
    Write-Host "Using existing LSP tree: $src"
} else {
    $extract = Join-Path $cacheDir "extract"
    $src = Join-Path $cacheDir "src"
    if ($Force) {
        Remove-Item $extract -Recurse -Force -ErrorAction SilentlyContinue
        Remove-Item $src -Recurse -Force -ErrorAction SilentlyContinue
    }
    if (-not (Test-Path $src)) {
        $fetch = {
            Write-Host "Fetching LSP $Version source..."
            Write-Host "  $SourceUrl"
            if (Get-Command curl.exe -ErrorAction SilentlyContinue) {
                & curl.exe -L --fail --retry 3 --retry-delay 2 --silent --show-error -o $tarPath $SourceUrl
                if ($LASTEXITCODE -ne 0) { Fail "curl failed with $LASTEXITCODE" }
            } else {
                Invoke-WebRequest -Uri $SourceUrl -OutFile $tarPath
            }
        }
        if (-not (Test-Path $tarPath)) { & $fetch }
        $hash = (Get-FileHash $tarPath -Algorithm SHA256).Hash.ToLower()
        if ($Pinned.ContainsKey($Version) -and $hash -ne $Pinned[$Version]) {
            Write-Host "Cached archive hash mismatch; re-downloading..." -ForegroundColor Yellow
            Remove-Item $tarPath -Force
            & $fetch
            $hash = (Get-FileHash $tarPath -Algorithm SHA256).Hash.ToLower()
        }
        if ($Pinned.ContainsKey($Version)) {
            if ($hash -ne $Pinned[$Version]) {
                Fail "SHA256 mismatch for LSP $Version`n  expected: $($Pinned[$Version])`n  actual:   $hash"
            }
            Write-Host "Source SHA256 verified: $hash"
        } else {
            Write-Host "WARNING: LSP $Version is not pinned; source SHA256 is $hash" -ForegroundColor Yellow
            Write-Host "         Add it to `$Pinned in this script after reviewing the release." -ForegroundColor Yellow
        }

        Write-Host "Extracting..."
        Remove-Item $extract -Recurse -Force -ErrorAction SilentlyContinue
        New-Item -ItemType Directory -Force $extract | Out-Null
        # Use the Windows bsdtar: MSYS2 tar treats "C:\..." as a remote host.
        $windowsTar = Join-Path $env:SystemRoot "System32\tar.exe"
        if (-not (Test-Path $windowsTar)) { $windowsTar = "tar.exe" }
        & $windowsTar -xzf $tarPath -C $extract
        if ($LASTEXITCODE -ne 0) { Fail "tar failed with $LASTEXITCODE" }
        $top = Get-ChildItem $extract -Directory | Select-Object -First 1
        if (-not $top) { Fail "the source archive did not contain a directory" }
        Move-Item $top.FullName $src
    } else {
        Write-Host "Using cached source: $src (pass -Force for a clean rebuild)"
    }
}

if (-not (Test-Path (Join-Path $src "modules\lsp-plugin-fw"))) {
    Write-Host "Source dependencies are missing; running 'make config' + 'make fetch'..."
    $modules = Join-Path $src "modules"
    if ($modules -and -not $SourceDir -and (Test-Path $modules)) {
        # A previous interrupted fetch leaves non-empty partial clones and
        # `git clone` then refuses to reuse the directory.
        Remove-Item $modules -Recurse -Force -ErrorAction SilentlyContinue
    }
    $posixSrc = & $cygpath -u $src
    $posixPrefix = & $cygpath -u $prefix
    $posixMake = & $cygpath -u $make
    $posixPhp = & $cygpath -u $php
    $qSrc = $posixSrc.Replace("'", "'\''")
    $qPrefix = $posixPrefix.Replace("'", "'\''")
    $qMake = $posixMake.Replace("'", "'\''")
    $env:PATH = "$toolchainBin;$($msys)\usr\bin;$env:PATH"
    $env:CC = "gcc"
    $env:CXX = "x86_64-w64-mingw32-g++"
    $env:AR = $arTool
    $env:PHP = $posixPhp
    $env:MAKE = $posixMake
    $fetch = "cd '$qSrc' && '$qMake' config FEATURES='lv2 ui' PREFIX='$qPrefix' && '$qMake' fetch"
    $code = Invoke-Bash $fetch $logPath
    if ($code -ne 0 -and -not $SourceDir) {
        Write-Host "Fetch failed; clearing partial modules and retrying once..."
        Remove-Item $modules -Recurse -Force -ErrorAction SilentlyContinue
        $code = Invoke-Bash $fetch $logPath
    }
    if ($code -ne 0) { Fail "make fetch failed; see $logPath" }
}

Enable-LspOptimizations $src

$optMarker = Join-Path $cacheDir "build-flags.txt"
$optFlags = "-O3 winpthread-static"
$oldFlags = if (Test-Path $optMarker) { (Get-Content -Raw $optMarker).Trim() } else { "" }
if ($oldFlags -ne $optFlags) {
    Write-Host "LSP optimization flags changed; clearing old build objects..."
    Remove-Item (Join-Path $src ".build") -Recurse -Force -ErrorAction SilentlyContinue
    Set-Content -Path $optMarker -Value $optFlags -Encoding ASCII
}

$posixSrc = & $cygpath -u $src
$posixPrefix = & $cygpath -u $prefix
$posixPhp = & $cygpath -u $php
$posixMake = & $cygpath -u $make

# Keep the build path free of spaces for the LSP makefiles, and put MinGW
# before any other compiler in PATH.
$env:PATH = "$toolchainBin;$($msys)\usr\bin;$env:PATH"
$env:CC = "gcc"
$env:CXX = "x86_64-w64-mingw32-g++"
$env:AR = $arTool
$env:PHP = $posixPhp
$env:MAKE = $posixMake

$quotedSrc = $posixSrc.Replace("'", "'\''")
$quotedPrefix = $posixPrefix.Replace("'", "'\''")
$quotedMake = $posixMake.Replace("'", "'\''")
$jobs = [Math]::Max(1, $Jobs)
$cmd = "cd '$quotedSrc' && '$quotedMake' config FEATURES='lv2 ui' PREFIX='$quotedPrefix' && '$quotedMake' -j$jobs && '$quotedMake' install"
Write-Host "Building LSP $Version (jobs=$jobs)..."
Write-Host "  log: $logPath"
$started = Get-Date
$exit = Invoke-Bash $cmd $logPath
if ($exit -ne 0) {
    Write-Host ""
    Write-Host "Last build log lines:" -ForegroundColor Yellow
    Get-Content $logPath -Tail 40 | ForEach-Object { Write-Host "  $_" }
    Fail "make failed with $exit; full log: $logPath"
}
$elapsed = (Get-Date) - $started
Write-Host "LSP build finished in $([int]$elapsed.TotalSeconds)s"

$bundle = Join-Path $prefix "lib\lv2\lsp-plugins.lv2"
if (-not (Test-Path $bundle)) {
    $bundle = Join-Path $prefix "lib64\lv2\lsp-plugins.lv2"
}
if (-not (Test-Path $bundle)) {
    Fail "the LV2 bundle was not installed under $prefix\lib\lv2"
}
$destBundle = Join-Path $root (Join-Path $Dest "lv2\lsp-plugins.lv2")
if (Test-Path $destBundle) { Remove-Item $destBundle -Recurse -Force }
New-Item -ItemType Directory -Force (Split-Path -Parent $destBundle) | Out-Null
Copy-Item $bundle $destBundle -Recurse -Force

# License texts travel with the binaries; the LGPL source offer is the pinned
# source archive and the release URL in the manifest.
foreach ($name in @("COPYING", "COPYING.LESSER")) {
    $from = Join-Path $src $name
    if (Test-Path $from) { Copy-Item $from (Join-Path $root (Join-Path $Dest $name)) -Force }
}

$dspDll = Join-Path $destBundle "lsp-plugins-lv2.dll"
$uiDll = Join-Path $destBundle "lsp-plugins-lv2ui.dll"
if (-not (Test-Path $dspDll)) { Fail "DSP DLL missing from the installed bundle" }
if (-not (Test-Path $uiDll)) { Fail "UI DLL missing from the installed bundle" }

foreach ($dll in @($dspDll, $uiDll)) {
    & $strip --strip-unneeded $dll
    if ($LASTEXITCODE -ne 0) { Fail "strip failed for $dll with exit $LASTEXITCODE" }
}
Write-Host "Stripped LSP DLL symbols and debug info."

$manifest = [ordered]@{
    version = $Version
    source = $SourceUrl
    source_sha256 = if ($Pinned.ContainsKey($Version)) { $Pinned[$Version] } else { $null }
    build = "MSYS2 MinGW-w64, FEATURES='lv2 ui', -O3, stripped, static winpthread"
    files = [ordered]@{
        "lv2/lsp-plugins.lv2/lsp-plugins-lv2.dll" = (Get-FileHash $dspDll -Algorithm SHA256).Hash.ToLower()
        "lv2/lsp-plugins.lv2/lsp-plugins-lv2ui.dll" = (Get-FileHash $uiDll -Algorithm SHA256).Hash.ToLower()
    }
    plugins = @(
        "http://lsp-plug.in/plugins/lv2/filter_mono"
        "http://lsp-plug.in/plugins/lv2/filter_stereo"
        "http://lsp-plug.in/plugins/lv2/gate_mono"
        "http://lsp-plug.in/plugins/lv2/gate_stereo"
        "http://lsp-plug.in/plugins/lv2/compressor_mono"
        "http://lsp-plug.in/plugins/lv2/compressor_stereo"
        "http://lsp-plug.in/plugins/lv2/limiter_mono"
        "http://lsp-plug.in/plugins/lv2/limiter_stereo"
    )
}
$manifestPath = Join-Path $root (Join-Path $Dest "manifest.json")
$manifest | ConvertTo-Json -Depth 6 | Set-Content -Encoding UTF8 $manifestPath

Write-Host "Regenerating the port table from the built TTLs..."
$portArgs = @("run", "-q", "-p", "lsp-ports", "--", "--bundle", $destBundle, "--version", $Version)
if ($CheckPorts) { $portArgs += "--check" } else { $portArgs += "--write" }
& cargo @portArgs
if ($LASTEXITCODE -ne 0) { Fail "lsp-ports failed; run it manually and review lsp-meta\src\generated.rs" }

Write-Host "Verifying the bundle is self-contained..."
& (Join-Path $PSScriptRoot "check-lsp-bundle.ps1") -Bundle $destBundle -Manifest $manifestPath

Write-Host ""
Write-Host "LSP runtime:"
Write-Host "  bundle:   $destBundle"
Write-Host "  manifest: $manifestPath"
Write-Host "  DSP:      $((Get-Item $dspDll).Length) bytes"
Write-Host "  UI:       $((Get-Item $uiDll).Length) bytes"
Write-Host "  version:  $Version"
