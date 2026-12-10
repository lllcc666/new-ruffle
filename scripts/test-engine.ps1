<#
.SYNOPSIS
  Run engine unit tests offline against the shared cache.
.DESCRIPTION
  Dot-sources scripts/import-env.ps1, then runs
  cargo test --offline --locked for the selected packages on the host
  target (no explicit --target: reuses the shared dev/test profile
  cache). With no selector (or -All) every listed package is tested.
.EXAMPLE
  ./scripts/test-engine.ps1 -Desktop
  ./scripts/test-engine.ps1 -FrontendUtils -Desktop
  ./scripts/test-engine.ps1 -All
#>
[CmdletBinding()]
param(
    [switch]$Core,
    [switch]$Wgpu,
    [switch]$Desktop,
    [switch]$FrontendUtils,
    [switch]$All
)

$ErrorActionPreference = "Stop"
$repoRoot = Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot "import-env.ps1")

$packages = @()
if ($All -or (-not ($Core -or $Wgpu -or $Desktop -or $FrontendUtils))) {
    $packages = @("ruffle_core", "ruffle_render_wgpu", "ruffle_frontend_utils", "ruffle_desktop")
} else {
    if ($Core) { $packages += "ruffle_core" }
    if ($Wgpu) { $packages += "ruffle_render_wgpu" }
    if ($FrontendUtils) { $packages += "ruffle_frontend_utils" }
    if ($Desktop) { $packages += "ruffle_desktop" }
}

$cargoArgs = @("test", "--offline", "--locked")
foreach ($package in $packages) {
    $cargoArgs += @("--package", $package)
}

$exitCode = 1
Push-Location $repoRoot
try {
    & cargo @cargoArgs
    $exitCode = $LASTEXITCODE
}
finally {
    Pop-Location
}
exit $exitCode
