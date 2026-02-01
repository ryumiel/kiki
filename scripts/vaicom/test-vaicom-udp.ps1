# test-vaicom-udp.ps1 - Send test request to VAICOM via Export.lua
#
# Sends a requestupdate message to port 33491, which Export.lua relays
# to RadioCommandDialogsPanel. Use this to verify the command path works.
#
# Usage: .\test-vaicom-udp.ps1
#
# After running, check for state chunks on port 33492 or use listen-vaicom-33492.ps1

$udp = New-Object System.Net.Sockets.UdpClient
$msg = '{"type":"mission.player.requestupdate","client":"JARVIS-TEST"}'
$bytes = [System.Text.Encoding]::UTF8.GetBytes($msg)

try {
    [void]$udp.Send($bytes, $bytes.Length, "127.0.0.1", 33491)
    Write-Host "Sent to 127.0.0.1:33491 (Export.lua):" -ForegroundColor Green
    Write-Host "  $msg" -ForegroundColor Gray
} catch {
    Write-Host "Failed to send: $_" -ForegroundColor Red
} finally {
    $udp.Close()
}

Write-Host ""
Write-Host "If successful, VAICOM will send 11 state chunks to port 33492." -ForegroundColor Cyan
Write-Host "Use listen-vaicom-33492.ps1 to capture them, or check dcs.log for debug output."
