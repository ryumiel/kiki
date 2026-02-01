# vaicom-debug-test-runner.ps1 - Comprehensive VAICOM debug test suite
#
# Coordinates all debug tests in sequence to diagnose VAICOM communication issues.
# Checks debug injection, port bindings, sends test packets, and analyzes results.
#
# Prerequisites:
#   1. Run inject-vaicom-debug.ps1 as Administrator FIRST
#   2. Restart DCS World after injecting debug code
#   3. Player must be IN COCKPIT (not menu/briefing)
#
# Usage:
#   .\vaicom-debug-test-runner.ps1                    # Full test
#   .\vaicom-debug-test-runner.ps1 -SkipPortCheck     # Skip port check (faster)
#   .\vaicom-debug-test-runner.ps1 -TimeoutMs 30000   # Custom timeout

param(
    [switch]$SkipPortCheck,
    [int]$TimeoutMs = 15000
)

$ErrorActionPreference = "Continue"

# Use environment variable for user profile path
$dcsLogPath = "$env:USERPROFILE\Saved Games\DCS.openbeta\Logs\dcs.log"
$radioPanel = "C:\Program Files\Eagle Dynamics\DCS World OpenBeta\Scripts\UI\RadioCommandDialogPanel\RadioCommandDialogsPanel.lua"

Write-Host "========================================" -ForegroundColor Cyan
Write-Host "   VAICOM Communication Debug Test" -ForegroundColor Cyan
Write-Host "========================================" -ForegroundColor Cyan
Write-Host ""

# Step 1: Check if debug logging is injected
Write-Host "[1/5] Checking if debug logging is injected..." -ForegroundColor Yellow
if (Test-Path $radioPanel) {
    $content = Get-Content $radioPanel -Raw
    if ($content -match "VAICOM-DEBUG") {
        Write-Host "  OK: Debug logging is present" -ForegroundColor Green
        
        # Also check for log module import
        if ($content -match "local\s+log\s*=\s*base\.require\('log'\)") {
            Write-Host "  OK: log module is imported" -ForegroundColor Green
        } else {
            Write-Host "  WARNING: log module import may be missing!" -ForegroundColor Yellow
            Write-Host "  Re-run inject-vaicom-debug.ps1 to fix" -ForegroundColor Yellow
        }
    } else {
        Write-Host "  WARNING: Debug logging NOT found!" -ForegroundColor Red
        Write-Host "  Run: powershell -ExecutionPolicy Bypass -File scripts\vaicom\inject-vaicom-debug.ps1" -ForegroundColor Yellow
        Write-Host "  (Must run as Administrator)" -ForegroundColor Yellow
    }
} else {
    Write-Host "  ERROR: RadioCommandDialogsPanel.lua not found at expected path" -ForegroundColor Red
}
Write-Host ""

# Step 2: Check port bindings
if (-not $SkipPortCheck) {
    Write-Host "[2/5] Checking VAICOM port bindings..." -ForegroundColor Yellow
    
    $ports = @(33491, 33334, 33492)
    foreach ($port in $ports) {
        $binding = netstat -ano | Select-String ":$port\s"
        if ($binding) {
            Write-Host "  Port $port`: BOUND" -ForegroundColor Green
            $binding | ForEach-Object { Write-Host "    $_" -ForegroundColor Gray }
        } else {
            Write-Host "  Port $port`: NOT BOUND" -ForegroundColor Red
        }
    }
    Write-Host ""
} else {
    Write-Host "[2/5] Skipping port check..." -ForegroundColor Gray
    Write-Host ""
}

# Step 3: Check recent DCS log for VAICOM activity
Write-Host "[3/5] Checking DCS log for recent VAICOM activity..." -ForegroundColor Yellow
if (Test-Path $dcsLogPath) {
    $recentVaicom = Get-Content $dcsLogPath -Tail 100 | Select-String "VAICOM"
    if ($recentVaicom) {
        Write-Host "  Found $($recentVaicom.Count) recent VAICOM log entries:" -ForegroundColor Green
        $recentVaicom | Select-Object -Last 5 | ForEach-Object { Write-Host "    $_" -ForegroundColor Gray }
    } else {
        Write-Host "  No recent VAICOM entries found" -ForegroundColor Yellow
    }
    
    $debugEntries = Get-Content $dcsLogPath -Tail 100 | Select-String "VAICOM-DEBUG"
    if ($debugEntries) {
        Write-Host "  Found $($debugEntries.Count) debug entries:" -ForegroundColor Cyan
        $debugEntries | ForEach-Object { Write-Host "    $_" -ForegroundColor Cyan }
    }
} else {
    Write-Host "  DCS log not found at $dcsLogPath" -ForegroundColor Red
}
Write-Host ""

# Step 4: Send test message to port 33491 (via Export.lua)
Write-Host "[4/5] Sending test message via Export.lua (port 33491)..." -ForegroundColor Yellow
$udpClient = New-Object System.Net.Sockets.UdpClient
$message = '{"type":"mission.player.requestupdate","client":"JARVIS-TEST"}'
$bytes = [System.Text.Encoding]::UTF8.GetBytes($message)
try {
    $udpClient.Send($bytes, $bytes.Length, "127.0.0.1", 33491) | Out-Null
    Write-Host "  Sent to 127.0.0.1:33491" -ForegroundColor Green
} catch {
    Write-Host "  Failed: $_" -ForegroundColor Red
}
$udpClient.Close()
Write-Host ""

# Step 5: Send direct test message to port 33334 (bypass Export.lua)
Write-Host "[5/5] Sending direct test to RadioCommandDialogsPanel (port 33334)..." -ForegroundColor Yellow
$udpClient = New-Object System.Net.Sockets.UdpClient
$message = '{"type":"mission.player.requestupdate","client":"JARVIS-DIRECT"}'
$bytes = [System.Text.Encoding]::UTF8.GetBytes($message)
try {
    $udpClient.Send($bytes, $bytes.Length, "127.0.0.1", 33334) | Out-Null
    Write-Host "  Sent to 127.0.0.1:33334" -ForegroundColor Green
} catch {
    Write-Host "  Failed: $_" -ForegroundColor Red
}
$udpClient.Close()
Write-Host ""

# Wait and check for response
Write-Host "Waiting 2 seconds for DCS to process..." -ForegroundColor Yellow
Start-Sleep -Seconds 2

Write-Host ""
Write-Host "========================================" -ForegroundColor Cyan
Write-Host "   Results" -ForegroundColor Cyan
Write-Host "========================================" -ForegroundColor Cyan
Write-Host ""

# Check for debug output
$debugOutput = Get-Content $dcsLogPath -Tail 50 | Select-String "VAICOM-DEBUG"
if ($debugOutput) {
    Write-Host "Debug output found:" -ForegroundColor Green
    $debugOutput | ForEach-Object { Write-Host "  $_" -ForegroundColor Cyan }
} else {
    Write-Host "No [VAICOM-DEBUG] output found in last 50 lines" -ForegroundColor Yellow
    Write-Host ""
    Write-Host "Possible causes:" -ForegroundColor Yellow
    Write-Host "  1. Debug logging not injected (run inject-vaicom-debug.ps1 as Admin)"
    Write-Host "  2. Player not in cockpit (vaicom_loop requires data.pUnit)"
    Write-Host "  3. DCS needs restart after injecting debug code"
    Write-Host "  4. log module not imported (re-run inject script)"
}

# Check for VAICOM received message
$receivedMsg = Get-Content $dcsLogPath -Tail 50 | Select-String "Received data from client"
if ($receivedMsg) {
    Write-Host ""
    Write-Host "Export.lua received our message:" -ForegroundColor Green
    $receivedMsg | ForEach-Object { Write-Host "  $_" -ForegroundColor Green }
}

Write-Host ""
Write-Host "To view full debug output:" -ForegroundColor Yellow
Write-Host "  Get-Content '$dcsLogPath' -Tail 100 | Select-String 'VAICOM'"
