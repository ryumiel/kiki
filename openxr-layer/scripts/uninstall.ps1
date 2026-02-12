#Requires -RunAsAdministrator
<#
.SYNOPSIS
    Uninstalls the Jarvis VR Overlay OpenXR layer from the system.

.DESCRIPTION
    This script:
    1. Removes the layer registration from HKLM
    2. Optionally removes the installation directory from Program Files

.PARAMETER RemoveFiles
    If specified, also removes the installation directory and files.

.EXAMPLE
    .\uninstall.ps1
    .\uninstall.ps1 -RemoveFiles
#>

param(
    [switch]$RemoveFiles
)

# Configuration
$installPath = "$env:ProgramFiles\JarvisVROverlay"
$registryPath = "HKLM:\SOFTWARE\Khronos\OpenXR\1\ApiLayers\Implicit"
$manifestPath = "$installPath\JarvisVROverlay.json"

# Verify admin privileges
$isAdmin = ([Security.Principal.WindowsPrincipal] [Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
if (!$isAdmin) {
    Write-Error "This script requires administrator privileges. Please run as Administrator."
    exit 1
}

Write-Host "Uninstalling Jarvis VR Overlay OpenXR Layer..." -ForegroundColor Cyan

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

# Optionally remove installation directory
if ($RemoveFiles) {
    if (Test-Path $installPath) {
        $confirm = Read-Host "Remove installation directory '$installPath'? (y/n)"
        if ($confirm -eq 'y' -or $confirm -eq 'Y') {
            try {
                Remove-Item -Path $installPath -Recurse -Force
                Write-Host "Removed installation directory: $installPath" -ForegroundColor Green
            }
            catch {
                Write-Error "Failed to remove installation directory: $_"
                exit 1
            }
        }
        else {
            Write-Host "Installation directory retained: $installPath" -ForegroundColor Yellow
        }
    }
    else {
        Write-Host "Installation directory not found: $installPath" -ForegroundColor Yellow
    }
}
else {
    Write-Host "Installation directory retained: $installPath (use -RemoveFiles to delete)" -ForegroundColor Yellow
}

Write-Host "`nUninstallation complete!" -ForegroundColor Green
exit 0
