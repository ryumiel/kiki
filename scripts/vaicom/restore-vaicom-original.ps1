# restore-vaicom-original.ps1 - Restore original RadioCommandDialogsPanel.lua
#
# Removes debug logging by restoring the backup created by inject-vaicom-debug.ps1.
# Use this before DCS updates or when done debugging.
#
# REQUIRES: Administrator privileges
#
# Usage: Run PowerShell as Administrator, then:
#   .\restore-vaicom-original.ps1

$luaPath = "C:\Program Files\Eagle Dynamics\DCS World OpenBeta\Scripts\UI\RadioCommandDialogPanel\RadioCommandDialogsPanel.lua"
# Use .debug-backup so this debug workflow keeps its own adjacent backup file
$backupPath = "$luaPath.debug-backup"

# Check if running as admin
$isAdmin = ([Security.Principal.WindowsPrincipal] [Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
if (-not $isAdmin) {
    Write-Host "ERROR: This script must be run as Administrator" -ForegroundColor Red
    Write-Host "Right-click PowerShell and select 'Run as Administrator'" -ForegroundColor Yellow
    exit 1
}

if (-not (Test-Path $backupPath)) {
    Write-Host "ERROR: Backup file not found at:" -ForegroundColor Red
    Write-Host "  $backupPath" -ForegroundColor Yellow
    Write-Host ""
    Write-Host "No backup exists. Either inject-vaicom-debug.ps1 was never run," -ForegroundColor Yellow
    Write-Host "or the backup was manually deleted." -ForegroundColor Yellow
    exit 1
}

Write-Host "Restoring original RadioCommandDialogsPanel.lua from backup..."
Copy-Item $backupPath $luaPath -Force

if ($?) {
    Write-Host "Done! Debug logging removed." -ForegroundColor Green
    Write-Host ""
    Write-Host "IMPORTANT: Restart DCS World for changes to take effect." -ForegroundColor Cyan
} else {
    Write-Host "ERROR: Failed to restore file." -ForegroundColor Red
    exit 1
}
