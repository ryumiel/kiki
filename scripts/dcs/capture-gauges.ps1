param(
    [Parameter(Mandatory)][string]$BiosRoot,
    [Parameter(Mandatory)][string]$DcsRoot,
    [Parameter(Mandatory)][string]$OutDir,
    [ValidateRange(1, 3600)][int]$Seconds = 30
)
$ErrorActionPreference = 'Stop'
$captureRepo = (Resolve-Path (Join-Path $PSScriptRoot '../..')).Path
$captureBios = (Resolve-Path -LiteralPath $BiosRoot).Path
$captureDcs = (Resolve-Path -LiteralPath $DcsRoot).Path
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$captureDir = (Resolve-Path -LiteralPath $OutDir).Path
$captureFile = Join-Path $captureDir 'capture.jsonl'
$manifestFile = Join-Path $captureDir 'manifest.json'
if ((Test-Path -LiteralPath $captureFile) -or (Test-Path -LiteralPath $manifestFile)) {
    throw 'Choose a new output directory; capture evidence is never overwritten.'
}
$captureSources = @(
    (Join-Path $captureBios 'lib/modules/aircraft_modules/F-14.lua'),
    (Join-Path $captureBios 'lib/modules/Module.lua'),
    (Join-Path $captureBios 'doc/json/F-14.json'),
    (Join-Path $captureBios 'doc/json/MetadataStart.json'),
    (Join-Path $captureBios 'doc/json/AircraftAliases.json'),
    (Join-Path $captureDcs 'autoupdate.cfg'),
    (Join-Path $captureDcs 'Mods/aircraft/F14/Cockpit/draw_args.lua'),
    (Join-Path $captureRepo 'contracts/aircraft/f-14/gauge-reconstruction.json')
)
$captureHashes = @($captureSources | ForEach-Object {
    @{ path = $_; sha256 = (Get-FileHash -LiteralPath $_ -Algorithm SHA256).Hash.ToLowerInvariant() }
})
Push-Location -LiteralPath $captureRepo
try {
    & cargo run -p kiki-dcs --example gauge_capture --offline -- $captureBios $captureDcs $Seconds |
        Set-Content -LiteralPath $captureFile -Encoding utf8
    if ($LASTEXITCODE -ne 0) { throw "Capture exited with code $LASTEXITCODE" }
} finally {
    Pop-Location
}
$captureManifest = @{
    utc = [DateTime]::UtcNow.ToString('o')
    sources = $captureHashes
    capture = @{ path = $captureFile; sha256 = (Get-FileHash -LiteralPath $captureFile -Algorithm SHA256).Hash.ToLowerInvariant() }
    conditions = $null
    cockpit_visual_evidence = $null
    independent_telemetry = $null
    validation_status = 'capture-only; no displayed-value comparison performed'
}
$captureManifest | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath $manifestFile -Encoding utf8
Write-Output $manifestFile
