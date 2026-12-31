# Build bwcompat for Windows.
#
#   .\scripts\build-release.ps1                       # fast release (ThinLTO), daily work
#   .\scripts\build-release.ps1 -Mode dist            # shipped build (Fat LTO, 1 CGU)
#   .\scripts\build-release.ps1 -CpuV3                # add -C target-cpu=x86-64-v3
#   .\scripts\build-release.ps1 -Mode dist -Pgo gen   # step 1: instrumented build
#   .\scripts\build-release.ps1 -Mode dist -Pgo use   # step 2: profile-use build
#
# PGO steps must use the same -Mode and -CpuV3 switch. Run the gen build
# (`bwcompat run --execute ...`) so it writes *.profraw into -PgoDir\raw,
# then run -Pgo use. The script merges the raw files with llvm-profdata.
param(
    [ValidateSet('fast', 'dist')] [string]$Mode = 'fast',
    [switch]$CpuV3,
    [ValidateSet('none', 'gen', 'use')] [string]$Pgo = 'none',
    [string]$PgoDir = 'target\pgo',
    [string[]]$ExtraArgs = @()
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

$profile = if ($Mode -eq 'dist') { 'dist' } else { 'release' }
$flags = @()
if ($CpuV3) { $flags += '-C target-cpu=x86-64-v3' }

if ($Pgo -ne 'none') {
    $absPgo = [System.IO.Path]::GetFullPath((Join-Path $root $PgoDir))
    if ($Pgo -eq 'gen') {
        New-Item -ItemType Directory -Force -Path (Join-Path $absPgo 'raw') | Out-Null
        $flags += "-Cprofile-generate=$absPgo\raw"
    } else {
        $rawDir = Join-Path $absPgo 'raw'
        $raw = @(Get-ChildItem -Path $rawDir -Filter '*.profraw' -ErrorAction SilentlyContinue)
        if ($raw.Count -eq 0) {
            throw "No .profraw files in $rawDir. Run a training build with -Pgo gen first."
        }
        $sysroot = (& rustc --print sysroot).Trim()
        $profdata = Join-Path $sysroot 'lib\rustlib\x86_64-pc-windows-msvc\bin\llvm-profdata.exe'
        if (-not (Test-Path $profdata)) {
            throw "llvm-profdata not found at $profdata. Install it with: rustup component add llvm-tools-preview"
        }
        $merged = Join-Path $absPgo 'merged.profdata'
        & $profdata merge -sparse ($raw | ForEach-Object { $_.FullName }) -o $merged
        if ($LASTEXITCODE -ne 0) { throw 'llvm-profdata merge failed' }
        $flags += "-Cprofile-use=$merged"
        $flags += '-Cllvm-args=-pgo-warn-missing-function'
    }
}

$oldRustFlags = $env:RUSTFLAGS
try {
    if ($flags.Count -gt 0) {
        $env:RUSTFLAGS = (($flags + @($oldRustFlags)) -join ' ').Trim()
    }
    Write-Host "Building profile=$profile RUSTFLAGS='$($env:RUSTFLAGS)'"
    & cargo build "--profile" $profile -p bwcompat --bin bwcompat --features native-pack @ExtraArgs
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
} finally {
    $env:RUSTFLAGS = $oldRustFlags
}

$out = if ($profile -eq 'dist') { 'target\dist\bwcompat.exe' } else { 'target\release\bwcompat.exe' }
Write-Host "Built $out"
