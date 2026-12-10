<#
.SYNOPSIS
  Discover this workstation's shared Rust toolchain / Cargo caches.
.DESCRIPTION
  Dot-sourceable environment bootstrap for the generic Ruffle engine.
  Priority: (1) variables already set in the caller stay untouched;
  (2) the untracked local file .ruffle-local-env.ps1 at the repository
  root is dot-sourced when present (it is expected to only fill variables
  that are still unset, so callers may override anything);
  (3) RUFFLE_ENGINE_ROOT defaults to this repository's root when unset.
  Run directly with -Check for a one-second cache health report.
.EXAMPLE
  . ./scripts/import-env.ps1
  pwsh -NoProfile -File ./scripts/import-env.ps1 -Check
#>
[CmdletBinding()]
param(
    [switch]$Check
)

$repoRoot = Split-Path -Parent $PSScriptRoot

if (-not $env:RUFFLE_ENGINE_ROOT) {
    $env:RUFFLE_ENGINE_ROOT = $repoRoot
}

$localEnvPath = Join-Path $repoRoot ".ruffle-local-env.ps1"
if (Test-Path -LiteralPath $localEnvPath) {
    . $localEnvPath
}

if ($Check) {
    $rustcVersion = "unknown"
    try {
        $v = & rustc --version 2>$null
        if ($LASTEXITCODE -eq 0 -and $v) { $rustcVersion = $v.Trim() }
    } catch { }
    Write-Host "RUFFLE_ENGINE_ROOT=$env:RUFFLE_ENGINE_ROOT"
    Write-Host "RUSTUP_HOME=$env:RUSTUP_HOME"
    Write-Host "CARGO_HOME=$env:CARGO_HOME"
    Write-Host "CARGO_TARGET_DIR=$env:CARGO_TARGET_DIR"
    Write-Host "rustc=$rustcVersion"
}
