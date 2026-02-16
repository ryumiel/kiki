param(
    [string]$SavedGamesPath,
    [switch]$Uninstall
)

$scriptRoot = $PSScriptRoot
$sourceExport = Join-Path $scriptRoot "dcs\JarvisExport.lua"

if (-not (Test-Path $sourceExport)) {
    Write-Host "Missing source file: $sourceExport" -ForegroundColor Red
    exit 1
}

$targets = @()
if ($SavedGamesPath -and $SavedGamesPath.Trim().Length -gt 0) {
    if (-not (Test-Path $SavedGamesPath)) {
        Write-Host "Saved Games path not found: $SavedGamesPath" -ForegroundColor Red
        exit 1
    }
    $targets += $SavedGamesPath
} else {
    $savedGamesRoot = Join-Path $env:USERPROFILE "Saved Games"
    foreach ($name in @("DCS.openbeta", "DCS")) {
        $path = Join-Path $savedGamesRoot $name
        if (Test-Path $path) {
            $targets += $path
        }
    }
}

if ($targets.Count -eq 0) {
    Write-Host "No DCS Saved Games directories found." -ForegroundColor Yellow
    Write-Host "Use -SavedGamesPath to specify a custom path." -ForegroundColor Yellow
    exit 1
}

foreach ($target in $targets) {
    $scriptsDir = Join-Path $target "Scripts"
    $exportFile = Join-Path $scriptsDir "JarvisExport.lua"

    if ($Uninstall) {
        if (Test-Path $exportFile) {
            Remove-Item -Path $exportFile -Force
            Write-Host "Removed JarvisExport.lua from: $target"
        } else {
            Write-Host "JarvisExport.lua not found in: $target"
        }
    } else {
        New-Item -ItemType Directory -Force -Path $scriptsDir | Out-Null
        Copy-Item -Path $sourceExport -Destination $exportFile -Force
        Write-Host "Installed JarvisExport.lua to: $target"
    }
}

if (-not $Uninstall) {
    Write-Host ""
    Write-Host "Add this line to your Saved Games\DCS(.*)\Scripts\Export.lua:" -ForegroundColor Cyan
    Write-Host "dofile(lfs.writedir()..[[Scripts\JarvisExport.lua]])" -ForegroundColor Cyan
    Write-Host ""
    Write-Host "Example Export.lua snippet:" -ForegroundColor Cyan
    Write-Host "--[[ JARVIS BEGIN EXPORT BLOCK ]]" -ForegroundColor Cyan
    Write-Host "local lfs_status, lfs = pcall(require, 'lfs')" -ForegroundColor Cyan
    Write-Host "if lfs_status and lfs and type(lfs.writedir) == ""function"" then" -ForegroundColor Cyan
    Write-Host "    dofile(lfs.writedir()..[[Scripts\JarvisExport.lua]])" -ForegroundColor Cyan
    Write-Host "end" -ForegroundColor Cyan
    Write-Host "--[[ JARVIS END EXPORT BLOCK ]]" -ForegroundColor Cyan
}
