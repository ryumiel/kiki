<#
.SYNOPSIS
    Downloads Vosk speech recognition library and model for local development.
.DESCRIPTION
    Idempotent script — skips downloads if files already exist and are extracted.
    Downloads to third_party/ directory relative to repo root.
.EXAMPLE
    powershell scripts/download-vosk.ps1
    powershell scripts/download-vosk.ps1 -Force   # Re-download even if exists
#>
param(
    [switch]$Force
)

$ErrorActionPreference = "Stop"

$RepoRoot = (Get-Item "$PSScriptRoot\..").FullName
$ThirdParty = Join-Path $RepoRoot "third_party"

$VoskVersion = "0.3.45"
$ModelName = "vosk-model-small-en-us-0.15"

$LibDir = Join-Path $ThirdParty "vosk-win64-$VoskVersion"
$ModelDir = Join-Path $ThirdParty $ModelName

$LibUrl = "https://github.com/alphacep/vosk-api/releases/download/v$VoskVersion/vosk-win64-$VoskVersion.zip"
$ModelUrl = "https://alphacephei.com/vosk/models/$ModelName.zip"

function Download-And-Extract {
    param(
        [string]$Url,
        [string]$TargetDir,
        [string]$Label
    )

    if ((Test-Path $TargetDir) -and -not $Force) {
        $items = Get-ChildItem $TargetDir -ErrorAction SilentlyContinue
        if ($items.Count -gt 0) {
            Write-Host "[SKIP] $Label already exists at $TargetDir" -ForegroundColor Green
            return
        }
    }

    $zipName = [System.IO.Path]::GetFileName($Url)
    $zipPath = Join-Path $ThirdParty $zipName

    if (-not (Test-Path $ThirdParty)) {
        New-Item -ItemType Directory -Path $ThirdParty -Force | Out-Null
    }

    Write-Host "[DOWNLOAD] $Label from $Url ..." -ForegroundColor Cyan
    try {
        $ProgressPreference = 'SilentlyContinue'
        Invoke-WebRequest -Uri $Url -OutFile $zipPath -UseBasicParsing
    } catch {
        Write-Error "Failed to download $Label : $_"
        return
    }

    Write-Host "[EXTRACT] $zipPath -> $ThirdParty" -ForegroundColor Cyan
    Expand-Archive -Path $zipPath -DestinationPath $ThirdParty -Force

    if (Test-Path $TargetDir) {
        Write-Host "[OK] $Label extracted to $TargetDir" -ForegroundColor Green
    } else {
        Write-Error "$Label extraction failed — expected directory $TargetDir not found"
    }

    Remove-Item $zipPath -Force -ErrorAction SilentlyContinue
}

Write-Host "=== Vosk Setup ===" -ForegroundColor Yellow
Write-Host "Repo root: $RepoRoot"
Write-Host ""

Download-And-Extract -Url $LibUrl -TargetDir $LibDir -Label "Vosk Library (win64 v$VoskVersion)"
Write-Host ""
Download-And-Extract -Url $ModelUrl -TargetDir $ModelDir -Label "Vosk Model ($ModelName)"

Write-Host ""
Write-Host "=== Done ===" -ForegroundColor Yellow

if (Test-Path (Join-Path $LibDir "libvosk.dll")) {
    Write-Host "Library:  $(Join-Path $LibDir 'libvosk.dll')" -ForegroundColor Green
} else {
    Write-Host "Library:  NOT FOUND (expected libvosk.dll in $LibDir)" -ForegroundColor Red
}

if (Test-Path (Join-Path $ModelDir "am")) {
    Write-Host "Model:    $ModelDir" -ForegroundColor Green
} else {
    Write-Host "Model:    NOT FOUND (expected am/ in $ModelDir)" -ForegroundColor Red
}
