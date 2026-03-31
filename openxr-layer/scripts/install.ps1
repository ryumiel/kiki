<#
.SYNOPSIS
    Registers the Kiki VR Overlay OpenXR layer from the local build tree in HKCU.

.DESCRIPTION
    This script:
    1. Creates the OpenXR API layer registry key if it doesn't exist
    2. Registers the layer as enabled (DWORD 0) in HKCU

    The manifest JSON is copied to the build directory by CMake (post-build step).

.EXAMPLE
    .\install.ps1
#>

param()

# Configuration — resolve to absolute path so the registry value is stable
$scriptDir = Split-Path -Parent $PSScriptRoot          # openxr-layer/
$installPath = Join-Path $scriptDir 'build\Release'
$dllPath = Join-Path $installPath 'KikiVROverlay.dll'
$manifestDest = Join-Path $installPath 'KikiVROverlay.json'
$registryPath = 'HKCU:\SOFTWARE\Khronos\OpenXR\1\ApiLayers\Implicit'

Write-Host "Installing Kiki VR Overlay OpenXR Layer (HKCU, dev build)..." -ForegroundColor Cyan

# Verify build output exists (DLL + manifest copied by CMake post-build)
if (!(Test-Path $dllPath)) {
    Write-Error "DLL not found at: $dllPath — run cmake --build --preset release first."
    exit 1
}

if (!(Test-Path $manifestDest)) {
    Write-Error "Manifest not found at: $manifestDest — run cmake --build --preset release first."
    exit 1
}

# Create registry key if it doesn't exist
try {
    if (!(Test-Path $registryPath)) {
        New-Item -Path $registryPath -Force | Out-Null
        Write-Host "Created registry key: $registryPath" -ForegroundColor Green
    }
    else {
        Write-Host "Registry key already exists: $registryPath" -ForegroundColor Yellow
    }
}
catch {
    Write-Error "Failed to create registry key: $_"
    exit 1
}

# Register the layer in HKCU
try {
    New-ItemProperty -Path $registryPath `
                     -Name $manifestDest `
                     -Value 0 `
                     -PropertyType DWord `
                     -Force | Out-Null
    Write-Host "Registered layer in HKCU (enabled)" -ForegroundColor Green
}
catch {
    Write-Error "Failed to register layer in HKCU: $_"
    exit 1
}

# Verify installation
try {
    $dllExists = Test-Path "$installPath\KikiVROverlay.dll"
    $manifestExists = Test-Path "$installPath\KikiVROverlay.json"
    $registryValue = Get-ItemProperty -Path $registryPath -Name $manifestDest -ErrorAction SilentlyContinue

    if ($dllExists -and $manifestExists -and $registryValue) {
        Write-Host "`nInstallation successful!" -ForegroundColor Green
        Write-Host "  DLL: $installPath\KikiVROverlay.dll" -ForegroundColor Green
        Write-Host "  Manifest: $installPath\KikiVROverlay.json" -ForegroundColor Green
        Write-Host "  Registry: $registryPath" -ForegroundColor Green
        Write-Host "  Status: Enabled (DWORD 0)" -ForegroundColor Green
        exit 0
    }
    else {
        Write-Error "Installation verification failed"
        exit 1
    }
}
catch {
    Write-Error "Failed to verify installation: $_"
    exit 1
}
