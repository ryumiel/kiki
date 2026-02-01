# listen-vaicom-33492.ps1 - Listen for VAICOM state chunks
#
# Binds to port 33492 and displays incoming UDP packets from VAICOM.
# VAICOM sends 11 state chunks after receiving a requestupdate command.
#
# Usage:
#   .\listen-vaicom-33492.ps1                    # Default 10 second timeout
#   .\listen-vaicom-33492.ps1 -TimeoutSeconds 30 # Custom timeout
#
# Note: Only one process can bind to 33492 at a time. Close other listeners first.

param(
    [int]$Port = 33492,
    [int]$TimeoutSeconds = 10
)

Write-Host "=== VAICOM State Chunk Listener ===" -ForegroundColor Cyan
Write-Host "Listening on 0.0.0.0:$Port for $TimeoutSeconds seconds..."
Write-Host "Send a request with: .\test-vaicom-udp.ps1"
Write-Host ""

try {
    $udpClient = New-Object System.Net.Sockets.UdpClient($Port)
} catch {
    Write-Host "ERROR: Cannot bind to port $Port" -ForegroundColor Red
    Write-Host "Another process may be using this port. Check with: .\check-ports.ps1" -ForegroundColor Yellow
    exit 1
}

$udpClient.Client.ReceiveTimeout = $TimeoutSeconds * 1000
$endpoint = New-Object System.Net.IPEndPoint([System.Net.IPAddress]::Any, 0)

$receivedCount = 0
$startTime = Get-Date
$chunkIds = @()

try {
    while (((Get-Date) - $startTime).TotalSeconds -lt $TimeoutSeconds) {
        try {
            $bytes = $udpClient.Receive([ref]$endpoint)
            $message = [System.Text.Encoding]::UTF8.GetString($bytes)
            $receivedCount++
            
            # Try to extract chunk ID (cid)
            if ($message -match '"cid"\s*:\s*(\d+)') {
                $cid = $matches[1]
                $chunkIds += $cid
                Write-Host "[Chunk $receivedCount] cid=$cid from $($endpoint.Address):$($endpoint.Port)" -ForegroundColor Green
            } else {
                Write-Host "[Chunk $receivedCount] From $($endpoint.Address):$($endpoint.Port)" -ForegroundColor Green
            }
            Write-Host "  $($message.Substring(0, [Math]::Min(150, $message.Length)))..." -ForegroundColor Gray
        } catch [System.Net.Sockets.SocketException] {
            # Timeout, continue loop
        }
    }
} finally {
    $udpClient.Close()
}

Write-Host ""
if ($receivedCount -gt 0) {
    Write-Host "SUCCESS: Received $receivedCount chunk(s)!" -ForegroundColor Green
    if ($chunkIds.Count -gt 0) {
        Write-Host "  Chunk IDs: $($chunkIds -join ', ')" -ForegroundColor Cyan
    }
    if ($receivedCount -eq 11) {
        Write-Host "  All 11 expected chunks received." -ForegroundColor Green
    } elseif ($receivedCount -lt 11) {
        Write-Host "  Expected 11 chunks, only received $receivedCount." -ForegroundColor Yellow
    }
} else {
    Write-Host "FAILED: No chunks received in $TimeoutSeconds seconds" -ForegroundColor Red
    Write-Host ""
    Write-Host "Possible causes:" -ForegroundColor Yellow
    Write-Host "  1. DCS not running or player not in cockpit"
    Write-Host "  2. No requestupdate was sent (run test-vaicom-udp.ps1)"
    Write-Host "  3. VAICOM not initialized"
}
