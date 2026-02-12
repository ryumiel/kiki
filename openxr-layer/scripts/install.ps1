#Requires -RunAsAdministrator
<#
.SYNOPSIS
    Installs the Jarvis VR Overlay OpenXR layer to Program Files and registers it in HKLM.

.DESCRIPTION
    This script:
    1. Copies the DLL and manifest to Program Files\JarvisVROverlay
    2. Creates the OpenXR API layer registry key if it doesn't exist
    3. Registers the layer as enabled (DWORD 0) in HKLM

.EXAMPLE
    .\install.ps1
#>

param()

# Configuration
$installPath = "$env:ProgramFiles\JarvisVROverlay"
$dllSource = ".\build\Release\JarvisVROverlay.dll"
$manifestSource = ".\manifest\JarvisVROverlay.json"
$registryPath = "HKLM:\SOFTWARE\Khronos\OpenXR\1\ApiLayers\Implicit"

# Verify admin privileges
$isAdmin = ([Security.Principal.WindowsPrincipal] [Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
if (!$isAdmin) {
    Write-Error "This script requires administrator privileges. Please run as Administrator."
    exit 1
}

Write-Host "Installing Jarvis VR Overlay OpenXR Layer..." -ForegroundColor Cyan

# Verify source files exist
if (!(Test-Path $dllSource)) {
    Write-Error "DLL not found at: $dllSource"
    exit 1
}

if (!(Test-Path $manifestSource)) {
    Write-Error "Manifest not found at: $manifestSource"
    exit 1
}

# Create installation directory
try {
    if (!(Test-Path $installPath)) {
        New-Item -ItemType Directory -Path $installPath -Force | Out-Null
        Write-Host "Created installation directory: $installPath" -ForegroundColor Green
    }
    else {
        Write-Host "Installation directory already exists: $installPath" -ForegroundColor Yellow
    }
}
catch {
    Write-Error "Failed to create installation directory: $_"
    exit 1
}

# Copy DLL
try {
    Copy-Item -Path $dllSource -Destination "$installPath\JarvisVROverlay.dll" -Force
    Write-Host "Copied DLL to: $installPath\JarvisVROverlay.dll" -ForegroundColor Green
}
catch {
    Write-Error "Failed to copy DLL: $_"
    exit 1
}

# Copy manifest
try {
    Copy-Item -Path $manifestSource -Destination "$installPath\JarvisVROverlay.json" -Force
    Write-Host "Copied manifest to: $installPath\JarvisVROverlay.json" -ForegroundColor Green
}
catch {
    Write-Error "Failed to copy manifest: $_"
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

# Register the layer in HKLM
$manifestPath = "$installPath\JarvisVROverlay.json"
try {
    New-ItemProperty -Path $registryPath `
                     -Name $manifestPath `
                     -Value 0 `
                     -PropertyType DWord `
                     -Force | Out-Null
    Write-Host "Registered layer in HKLM (enabled)" -ForegroundColor Green
}
catch {
    Write-Error "Failed to register layer in HKLM: $_"
    exit 1
}

# Verify installation
try {
    $dllExists = Test-Path "$installPath\JarvisVROverlay.dll"
    $manifestExists = Test-Path "$installPath\JarvisVROverlay.json"
    $registryValue = Get-ItemProperty -Path $registryPath -Name $manifestPath -ErrorAction SilentlyContinue
    
    if ($dllExists -and $manifestExists -and $registryValue) {
        Write-Host "`nInstallation successful!" -ForegroundColor Green
        Write-Host "  DLL: $installPath\JarvisVROverlay.dll" -ForegroundColor Green
        Write-Host "  Manifest: $installPath\JarvisVROverlay.json" -ForegroundColor Green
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
