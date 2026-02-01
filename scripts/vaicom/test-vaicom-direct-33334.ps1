# test-vaicom-direct-33334.ps1 - Send request directly to RadioCommandDialogsPanel
#
# Sends a requestupdate directly to port 33334, bypassing Export.lua.
# This helps isolate whether issues are in Export.lua or RadioCommandDialogsPanel.
#
# Usage:
#   .\test-vaicom-direct-33334.ps1
#   .\test-vaicom-direct-33334.ps1 -Port 33334 -Address "127.0.0.1"
#
# After running, check dcs.log for VAICOM-DEBUG entries (if debug logging is injected).

param(
    [int]$Port = 33334,
    [string]$Address = "127.0.0.1"
)

Write-Host "=== Direct RadioCommandDialogsPanel Test ===" -ForegroundColor Cyan
Write-Host "Sending directly to $Address`:$Port (bypassing Export.lua relay)"
Write-Host ""

$udpClient = New-Object System.Net.Sockets.UdpClient
$message = '{"type":"mission.player.requestupdate","client":"JARVIS-DIRECT"}'
$bytes = [System.Text.Encoding]::UTF8.GetBytes($message)

Write-Host "Sending: $message" -ForegroundColor Yellow

try {
    $udpClient.Send($bytes, $bytes.Length, $Address, $Port) | Out-Null
    Write-Host "Sent successfully to $Address`:$Port" -ForegroundColor Green
} catch {
    Write-Host "Failed to send: $_" -ForegroundColor Red
}

$udpClient.Close()

Write-Host ""
Write-Host "If RadioCommandDialogsPanel receives this (with debug logging), you'll see in dcs.log:" -ForegroundColor Cyan
Write-Host "  [VAICOM-DEBUG] RemoteInputs RECEIVED: ..."
Write-Host "  [VAICOM-DEBUG] Message type=mission.player.requestupdate client=JARVIS-DIRECT"
Write-Host ""
Write-Host "Check with:" -ForegroundColor Yellow
Write-Host '  Get-Content "$env:USERPROFILE\Saved Games\DCS.openbeta\Logs\dcs.log" -Tail 50 | Select-String "VAICOM"'
