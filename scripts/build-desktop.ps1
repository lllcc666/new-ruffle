<# 
.SYNOPSIS
  Build the Windows desktop player (ruffle_desktop.exe).
.DESCRIPTION
  Generic, portable build entry point. If an untracked local environment
  file (.ruffle-local-env.ps1) exists next to this script's repository
  root, it is dot-sourced first so a machine can reuse shared Cargo /
  rustup caches. Nothing machine-specific is required otherwise.
.EXAMPLE
  ./scripts/build-desktop.ps1
  ./scripts/build-desktop.ps1 -Profile debug -Offline
  ./scripts/build-desktop.ps1 -Profile release -OutputDir ./artifacts/desktop-release
#>
[CmdletBinding()]
param(
    [ValidateSet("debug", "release")]
    [string]$Profile = "release",
    [string]$OutputDir,
    [switch]$Offline
)

$ErrorActionPreference = "Stop"

$repoRoot = Split-Path -Parent $PSScriptRoot
$localEnv = Join-Path $repoRoot ".ruffle-local-env.ps1"
if (Test-Path -LiteralPath $localEnv) {
    Write-Host "Importing local environment: $localEnv"
    . $localEnv
}

if (-not $OutputDir) {
    $OutputDir = Join-Path $repoRoot ("artifacts/desktop-" + $Profile)
}
New-Item -ItemType Directory -Force -Path $OutputDir | Out-Null
$OutputDir = (Resolve-Path -LiteralPath $OutputDir).Path

$cargoArgs = @("build", "-p", "ruffle_desktop")
if ($Profile -eq "release") {
    $cargoArgs += "--release"
}
if ($Offline) {
    $cargoArgs += "--offline"
}

Push-Location $repoRoot
try {
    & cargo @cargoArgs
    if ($LASTEXITCODE -ne 0) {
        throw "cargo build failed with exit code $LASTEXITCODE"
    }
}
finally {
    Pop-Location
}

$profileDir = Join-Path $repoRoot ("target/" + $Profile)
if ($env:CARGO_TARGET_DIR) {
    $profileDir = Join-Path $env:CARGO_TARGET_DIR $Profile
}
$exe = Join-Path $profileDir "ruffle_desktop.exe"
if (-not (Test-Path -LiteralPath $exe)) {
    throw "Built executable not found: $exe"
}

$destExe = Join-Path $OutputDir "ruffle_desktop.exe"
Copy-Item -LiteralPath $exe -Destination $destExe -Force
Write-Host "Built: $destExe"

$gitCommit = "unknown"
try {
    $head = & git -C $repoRoot rev-parse HEAD 2>$null
    if ($LASTEXITCODE -eq 0 -and $head) { $gitCommit = $head.Trim() }
} catch { }

$rustcVersion = "unknown"
try {
    $v = & rustc --version 2>$null
    if ($LASTEXITCODE -eq 0 -and $v) { $rustcVersion = $v.Trim() }
} catch { }

$provenance = [ordered]@{
    product     = "ruffle_desktop"
    version     = "0.8.0"
    profile     = $Profile
    offline     = [bool]$Offline
    builtAtUtc  = (Get-Date).ToUniversalTime().ToString("o")
    gitCommit   = $gitCommit
    rustc       = $rustcVersion
    executable  = "ruffle_desktop.exe"
}
$provenancePath = Join-Path $OutputDir "provenance.json"
$provenance | ConvertTo-Json | Set-Content -LiteralPath $provenancePath -Encoding utf8
Write-Host "Provenance: $provenancePath"
