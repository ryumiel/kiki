#Requires -RunAsAdministrator
<#
.SYNOPSIS
    Toggles the Jarvis VR Overlay OpenXR layer between enabled and disabled states.

.DESCRIPTION
    This script:
    1. Reads the current DWORD value from HKLM
    2. Sets it to 0 (enabled) or 1 (disabled) based on the parameter
    3. If no parameter is provided, toggles the current state

.PARAMETER Enable
    Enable the layer (set DWORD to 0).

.PARAMETER Disable
    Disable the layer (set DWORD to 1).

.EXAMPLE
    .\toggle.ps1                # Toggle current state
    .\toggle.ps1 -Enable        # Enable the layer
    .\toggle.ps1 -Disable       # Disable the layer
#>

param(
    [switch]$Enable,
    [switch]$Disable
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

# Verify layer is installed
try {
    $registryValue = Get-ItemProperty -Path $registryPath -Name $manifestPath -ErrorAction SilentlyContinue
    if (!$registryValue) {
        Write-Error "Layer not found in registry. Please run install.ps1 first."
        exit 1
    }
}
catch {
    Write-Error "Failed to read registry: $_"
    exit 1
}

# Get current value
$currentValue = $registryValue.$manifestPath
Write-Host "Current state: $(if ($currentValue -eq 0) { 'Enabled' } else { 'Disabled' })" -ForegroundColor Cyan

# Determine new value
$newValue = $null
if ($Enable -and $Disable) {
    Write-Error "Cannot specify both -Enable and -Disable"
    exit 1
}
elseif ($Enable) {
    $newValue = 0
}
elseif ($Disable) {
    $newValue = 1
}
else {
    # Toggle current state
    $newValue = if ($currentValue -eq 0) { 1 } else { 0 }
}

# Set new value
try {
    Set-ItemProperty -Path $registryPath -Name $manifestPath -Value $newValue
    Write-Host "New state: $(if ($newValue -eq 0) { 'Enabled' } else { 'Disabled' })" -ForegroundColor Green
    Write-Host "Toggle successful!" -ForegroundColor Green
    exit 0
}
catch {
    Write-Error "Failed to toggle layer state: $_"
    exit 1
}
