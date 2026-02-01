# check-ports.ps1 - Check VAICOM UDP port bindings
#
# Shows which processes have bound the VAICOM communication ports.
# No admin rights required.
#
# Ports:
#   33491 - Export.lua receives commands from Jarvis
#   33492 - VAICOM sends state chunks to Jarvis  
#   33334 - RadioCommandDialogsPanel receives (internal relay)
#   44111 - Radio events (ATC, tanker responses)
#
# Usage: .\check-ports.ps1

Write-Host "VAICOM Port Bindings:" -ForegroundColor Cyan
Write-Host ""

$ports = @(33491, 33492, 33334, 44111)
$found = $false

foreach ($port in $ports) {
    $endpoint = Get-NetUDPEndpoint -ErrorAction SilentlyContinue | Where-Object { $_.LocalPort -eq $port }
    if ($endpoint) {
        $found = $true
        $proc = Get-Process -Id $endpoint.OwningProcess -ErrorAction SilentlyContinue
        $procName = if ($proc) { $proc.ProcessName } else { "Unknown" }
        Write-Host "  Port $port : BOUND by $procName (PID $($endpoint.OwningProcess))" -ForegroundColor Green
    } else {
        Write-Host "  Port $port : not bound" -ForegroundColor Yellow
    }
}

if (-not $found) {
    Write-Host ""
    Write-Host "No VAICOM ports are currently bound." -ForegroundColor Yellow
    Write-Host "Is DCS World running with a player in the cockpit?" -ForegroundColor Gray
}
