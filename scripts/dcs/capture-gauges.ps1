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
$captureEncoding = [System.Text.UTF8Encoding]::new($false)
$captureConsoleEncoding = [Console]::OutputEncoding
$captureWriter = $null
Push-Location -LiteralPath $captureRepo
try {
    $captureWriter = [System.IO.StreamWriter]::new($captureFile, $false, $captureEncoding)
    $captureWriter.NewLine = "`n"
    [Console]::OutputEncoding = $captureEncoding
    & cargo run -p kiki-dcs --example gauge_capture --offline -- $captureBios $captureDcs $Seconds |
        ForEach-Object { $captureWriter.WriteLine([string]$_) }
    if ($LASTEXITCODE -ne 0) { throw "Capture exited with code $LASTEXITCODE" }
} finally {
    try {
        if ($null -ne $captureWriter) { $captureWriter.Dispose() }
    } finally {
        try {
            [Console]::OutputEncoding = $captureConsoleEncoding
        } finally {
            Pop-Location
        }
    }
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
$captureManifestJson = ($captureManifest | ConvertTo-Json -Depth 8).Replace("`r`n", "`n") + "`n"
[System.IO.File]::WriteAllText($manifestFile, $captureManifestJson, $captureEncoding)
Write-Output $manifestFile
