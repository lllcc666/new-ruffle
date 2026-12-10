<#
.SYNOPSIS
  Build the Windows desktop player (ruffle_desktop.exe) against the shared cache.
.DESCRIPTION
  Generic, portable build entry point shared by every project that uses
  this engine. It imports scripts/import-env.ps1 first, so all projects
  on this workstation compile into the same shared CARGO_TARGET_DIR with
  --locked --target x86_64-pc-windows-msvc and reuse one another's
  registry-dependency artifacts (zero recompiles for unchanged crates).

  Unless -Force is given, an existing executable is reused verbatim
  (zero rebuild) only when the tree is clean and its provenance.json
  signature matches the current recipe exactly.
.EXAMPLE
  ./scripts/build-desktop.ps1
  ./scripts/build-desktop.ps1 -Profile debug -Offline
  ./scripts/build-desktop.ps1 -Profile release -Offline -CheckReuse
  ./scripts/build-desktop.ps1 -Profile release -OutputExe ./out/ruffle_desktop.exe
#>
[CmdletBinding()]
param(
    [ValidateSet("debug", "release")]
    [string]$Profile = "release",
    [ValidateNotNullOrEmpty()]
    [string]$Target = "x86_64-pc-windows-msvc",
    [string]$OutputDir,
    [string]$OutputExe,
    [switch]$Offline,
    [switch]$CheckReuse,
    [switch]$Force
)

$ErrorActionPreference = "Stop"
$stopwatch = [System.Diagnostics.Stopwatch]::StartNew()

$repoRoot = Split-Path -Parent $PSScriptRoot
. (Join-Path $PSScriptRoot "import-env.ps1")

if ($OutputExe) {
    $destExe = if ([System.IO.Path]::IsPathRooted($OutputExe)) { $OutputExe } else { Join-Path $repoRoot $OutputExe }
    $destDir = Split-Path -Parent $destExe
} else {
    if (-not $OutputDir) {
        $OutputDir = Join-Path $repoRoot ("artifacts/desktop-" + $Profile)
    }
    $destDir = $OutputDir
    $destExe = Join-Path $destDir "ruffle_desktop.exe"
}
New-Item -ItemType Directory -Force -Path $destDir | Out-Null
$destDir = (Resolve-Path -LiteralPath $destDir).Path
$destExe = Join-Path $destDir "ruffle_desktop.exe"
$provenancePath = Join-Path $destDir "provenance.json"

$recipeCommit = "unknown"
try {
    $head = & git -C $repoRoot rev-parse HEAD 2>$null
    if ($LASTEXITCODE -eq 0 -and $head) { $recipeCommit = $head.Trim() }
} catch { }

$sourceDirty = $false
try {
    $status = & git -C $repoRoot status --porcelain --untracked-files=normal 2>$null
    if ($LASTEXITCODE -eq 0 -and $status) { $sourceDirty = $true }
} catch { }

$rustcVersion = "unknown"
try {
    $v = & rustc --version 2>$null
    if ($LASTEXITCODE -eq 0 -and $v) { $rustcVersion = $v.Trim() }
} catch { }

# Zero-rebuild reuse: only a clean-tree build may be reused. The recorded
# signature must match the current recipe exactly (same commit, compiler,
# profile and target, recorded as not dirty) and the existing executable
# must still hash to the recorded runtime hash. A dirty tree never reuses.
if ($CheckReuse) {
    Write-Host "CheckReuse: verifying existing executable signature before building."
}
if (-not $Force -and (Test-Path -LiteralPath $destExe) -and (Test-Path -LiteralPath $provenancePath)) {
    try {
        $existing = Get-Content -LiteralPath $provenancePath -Raw | ConvertFrom-Json
        $existingHash = (Get-FileHash -LiteralPath $destExe -Algorithm SHA256).Hash
        $existingDirty = [bool]$existing.source_dirty
        $signatureMatches = (-not $sourceDirty) -and (-not $existingDirty) -and
            ($existing.recipe_commit -eq $recipeCommit) -and
            ($existing.rustc_version -eq $rustcVersion) -and
            ($existing.runtime_sha256 -eq $existingHash) -and
            ($existing.profile -eq $Profile) -and
            ($existing.target -eq $Target)
        if ($signatureMatches) {
            Write-Host ("Reusing existing " + $destExe + " (recipe_commit=" + $recipeCommit + ", rustc=" + $rustcVersion + ", elapsed=" + [int]$stopwatch.Elapsed.TotalSeconds + "s)")
            exit 0
        }
        Write-Host "Existing executable signature does not match the current recipe; rebuilding."
    } catch {
        Write-Host "Could not verify existing executable signature; rebuilding."
    }
}

$cargoArgs = @("build", "--locked", "--package", "ruffle_desktop", "--bin", "ruffle_desktop", "--target", $Target)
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

if ($env:CARGO_TARGET_DIR) {
    $profileDir = Join-Path (Join-Path $env:CARGO_TARGET_DIR $Target) $Profile
} else {
    $profileDir = Join-Path (Join-Path (Join-Path $repoRoot "target") $Target) $Profile
}
$builtExe = Join-Path $profileDir "ruffle_desktop.exe"
if (-not (Test-Path -LiteralPath $builtExe)) {
    throw "Built executable not found: $builtExe"
}

Copy-Item -LiteralPath $builtExe -Destination $destExe -Force
Write-Host "Built: $destExe"

$cargoLockHash = (Get-FileHash -LiteralPath (Join-Path $repoRoot "Cargo.lock") -Algorithm SHA256).Hash
$runtimeHash = (Get-FileHash -LiteralPath $destExe -Algorithm SHA256).Hash

$provenance = [ordered]@{
    product           = "ruffle_desktop"
    version           = "0.8.0"
    profile           = $Profile
    target            = $Target
    offline           = [bool]$Offline
    recipe_commit     = $recipeCommit
    source_dirty      = $sourceDirty
    cargo_lock_sha256 = $cargoLockHash
    rustc_version     = $rustcVersion
    runtime_sha256    = $runtimeHash
    built_at_utc      = (Get-Date).ToUniversalTime().ToString("o")
    executable        = "ruffle_desktop.exe"
}
$provenance | ConvertTo-Json | Set-Content -LiteralPath $provenancePath -Encoding utf8
Write-Host "Provenance: $provenancePath"
Write-Host ("Elapsed: " + [int]$stopwatch.Elapsed.TotalSeconds + "s")
