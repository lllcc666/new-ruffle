# Template for .ruffle-local-env.ps1 (copy next to the repository root,
# customize the paths for your workstation, never commit the result).
#
# scripts/import-env.ps1 dot-sources .ruffle-local-env.ps1 when present.
# Every assignment below is guarded: variables already set by the caller
# always win, so CI or a calling project script can override any cache.

if (-not $env:RUSTUP_HOME) {
    $env:RUSTUP_HOME = Join-Path $env:TEMP "ruffle-pool-YOUR-ID\rustup"
}
if (-not $env:CARGO_HOME) {
    $env:CARGO_HOME = "C:\path\to\shared-cargo-home"
}
if (-not $env:CARGO_TARGET_DIR) {
    $env:CARGO_TARGET_DIR = "C:\path\to\shared-cargo-target-dir"
}
if (-not $env:PATH -or (($env:PATH -split ";") -notcontains "C:\path\to\rustup-bin")) {
    $env:PATH = "C:\path\to\rustup-bin;" + $env:PATH
}
