<#
.SYNOPSIS
    Uninstalls the Kiki VR Overlay OpenXR layer from the system.

.DESCRIPTION
    This script:
    1. Removes the layer registration from HKCU
    2. Optionally removes the copied manifest from the build directory

.PARAMETER RemoveFiles
    If specified, also removes the copied manifest from the build directory.

.EXAMPLE
    .\uninstall.ps1
    .\uninstall.ps1 -RemoveFiles
#>

param(
    [switch]$RemoveFiles
)

# Configuration
$scriptDir = Split-Path -Parent $PSScriptRoot
$installPath = Join-Path $scriptDir 'build\Release'
$registryPath = 'HKCU:\SOFTWARE\Khronos\OpenXR\1\ApiLayers\Implicit'
$manifestPath = Join-Path $installPath 'KikiVROverlay.json'

Write-Host "Uninstalling Kiki VR Overlay OpenXR Layer..." -ForegroundColor Cyan

# Remove registry value
try {
    $registryValue = Get-ItemProperty -Path $registryPath -Name $manifestPath -ErrorAction SilentlyContinue
    if ($registryValue) {
        Remove-ItemProperty -Path $registryPath -Name $manifestPath -Force
        Write-Host "Removed registry entry: $registryPath" -ForegroundColor Green
    }
    else {
        Write-Host "Registry entry not found (already uninstalled?)" -ForegroundColor Yellow
    }
}
catch {
    Write-Error "Failed to remove registry entry: $_"
    exit 1
}

# Optionally remove copied manifest from build directory
if ($RemoveFiles) {
    if (Test-Path $manifestPath) {
        try {
            Remove-Item -Path $manifestPath -Force
            Write-Host "Removed manifest: $manifestPath" -ForegroundColor Green
        }
        catch {
            Write-Error "Failed to remove manifest: $_"
            exit 1
        }
    }
    else {
        Write-Host "Manifest not found: $manifestPath" -ForegroundColor Yellow
    }
}
else {
    Write-Host "Manifest retained: $manifestPath (use -RemoveFiles to delete)" -ForegroundColor Yellow
}

Write-Host "`nUninstallation complete!" -ForegroundColor Green
exit 0
