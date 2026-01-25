param(
    [string]$SavedGamesPath,
    [switch]$LegacyLua
)

if (-not $LegacyLua) {
    Write-Host "------------------------------------------------------------------" -ForegroundColor Yellow
    Write-Host "NOTICE: Jarvis Lua hooks are now DEPRECATED." -ForegroundColor Yellow
    Write-Host "VAICOM PRO is now the primary integration method for DCS." -ForegroundColor Cyan
    Write-Host "Lua hooks are no longer installed by default." -ForegroundColor White
    Write-Host ""
    Write-Host "To install legacy Lua hooks anyway, run with: -LegacyLua" -ForegroundColor White
    Write-Host "------------------------------------------------------------------" -ForegroundColor Yellow
    exit 0
}

$scriptRoot = $PSScriptRoot
$sourceHook = Join-Path $scriptRoot "dcs\deprecated\JarvisHook.lua"
$sourceJarvis = Join-Path $scriptRoot "dcs\deprecated\Jarvis"

if (-not (Test-Path $sourceHook)) {
    Write-Host "Missing source file: $sourceHook" -ForegroundColor Red
    exit 1
}

if (-not (Test-Path $sourceJarvis)) {
    Write-Host "Missing source folder: $sourceJarvis" -ForegroundColor Red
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
    foreach ($name in @("DCS", "DCS.openbeta")) {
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
    $hooksDir = Join-Path $target "Scripts\Hooks"
    $jarvisDir = Join-Path $target "Scripts\Jarvis"

    New-Item -ItemType Directory -Force -Path $hooksDir | Out-Null
    New-Item -ItemType Directory -Force -Path $jarvisDir | Out-Null

    Copy-Item -Path $sourceHook -Destination (Join-Path $hooksDir "JarvisHook.lua") -Force
    Copy-Item -Path (Join-Path $sourceJarvis "*") -Destination $jarvisDir -Recurse -Force

    Write-Host "Installed Jarvis scripts to: $target"
}

Write-Host "";
Write-Host "Add this block to Saved Games\DCS(.*)\Scripts\Export.lua:" -ForegroundColor Cyan
Write-Host "--[[ JARVIS BEGIN EXPORT BLOCK ]]" -ForegroundColor Cyan
Write-Host "local lfs_status, lfs = pcall(require, 'lfs')" -ForegroundColor Cyan
Write-Host "if lfs_status and lfs and type(lfs.writedir) == \"function\" then" -ForegroundColor Cyan
Write-Host "    local exportPath = lfs.writedir() .. [[Scripts\\Jarvis\\Jarvis.lua]]" -ForegroundColor Cyan
Write-Host "    local export_status, err = pcall(dofile, exportPath)" -ForegroundColor Cyan
Write-Host "    if not export_status then" -ForegroundColor Cyan
Write-Host "        log.write(\"JARVIS\", log.ERROR, \"Failed to execute Jarvis.lua: \" .. tostring(err))" -ForegroundColor Cyan
Write-Host "    end" -ForegroundColor Cyan
Write-Host "else" -ForegroundColor Cyan
Write-Host "    log.write(\"JARVIS\", log.ERROR, \"Failed to load LuaFileSystem\")" -ForegroundColor Cyan
Write-Host "end" -ForegroundColor Cyan
Write-Host "--[[ JARVIS END EXPORT BLOCK ]]" -ForegroundColor Cyan
