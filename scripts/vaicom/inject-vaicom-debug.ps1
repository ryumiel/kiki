# Injects debug logging into RadioCommandDialogsPanel.lua
# Run as Administrator
# Uses log.write() which works in GUI Lua environment (base.print does NOT output to dcs.log)
#
# IMPORTANT: This script also injects the log module import which is required for log.write() to work.
# The log module is NOT imported by default in RadioCommandDialogsPanel.lua.

$luaPath = "C:\Program Files\Eagle Dynamics\DCS World OpenBeta\Scripts\UI\RadioCommandDialogPanel\RadioCommandDialogsPanel.lua"

# Check if running as admin
$isAdmin = ([Security.Principal.WindowsPrincipal] [Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
if (-not $isAdmin) {
    Write-Host "ERROR: This script must be run as Administrator" -ForegroundColor Red
    Write-Host "Right-click PowerShell and select 'Run as Administrator'" -ForegroundColor Yellow
    exit 1
}

# Backup original file (use .debug-backup to avoid conflict with vaicom-patcher's .lua.bak)
$backupPath = "$luaPath.debug-backup"
if (-not (Test-Path $backupPath)) {
    Write-Host "Creating backup at $backupPath"
    Copy-Item $luaPath $backupPath
} else {
    Write-Host "Restoring from backup first..."
    Copy-Item $backupPath $luaPath -Force
}

# Read the file as lines
$lines = Get-Content $luaPath

Write-Host "Applying debug patches using log.write() (works in GUI Lua)..."

$newLines = @()
$patchCount = 0
$insideVaicomLoop = $false
$insideRemoteInputs = $false
$insideInitStart = $false
$insideProcessRemote = $false
$insideSendUpdateAll = $false
$logModuleInjected = $false

for ($i = 0; $i -lt $lines.Count; $i++) {
    $line = $lines[$i]
    
    # Inject log module import after the Gui require (last of the standard requires at file top)
    # This is required for log.write() to work - the log module is NOT imported by default!
    if (-not $logModuleInjected -and $line -match "^local\s+Gui\s*=\s*base\.require\('dxgui'\)") {
        $newLines += $line
        $newLines += "local   log         = base.require('log')  -- [VAICOM-DEBUG] Required for log.write()"
        $logModuleInjected = $true
        $patchCount++
        Write-Host "  - Injected log module import (required for log.write)" -ForegroundColor Green
        continue
    }
    
    # Track when we enter vaicom_loop function
    if ($line -match "^local function vaicom_loop\(\)") {
        $insideVaicomLoop = $true
        # Insert counter declaration BEFORE the function
        $newLines += "local vaicom_debug_counter = 0  -- [VAICOM-DEBUG] iteration counter"
        $newLines += $line
        $patchCount++
        Write-Host "  - Inserted debug counter before vaicom_loop()" -ForegroundColor Green
        continue
    }
    
    # Add debug logging after JSON require INSIDE vaicom_loop (has leading tab and specific comment)
    if ($insideVaicomLoop -and $line -match "^\s+local\s+JSON\s*=\s*base\.require\('JSON'\)\s*--.*weird error") {
        $newLines += $line
        # Add debug logging after this line - using log.write instead of base.print
        $newLines += "`t-- [VAICOM-DEBUG] Log loop execution every 500 iterations"
        $newLines += "`tvaicom_debug_counter = vaicom_debug_counter + 1"
        $newLines += "`tif vaicom_debug_counter % 500 == 1 then"
        $newLines += "`t`tlog.write('VAICOM.GUI', log.INFO, '[DEBUG] vaicom_loop iter=' .. vaicom_debug_counter .. ', receiver=' .. base.tostring(base.vaicom and base.vaicom.receiver ~= nil) .. ', init=' .. base.tostring(data.initialized) .. ', pUnit=' .. base.tostring(data.pUnit ~= nil))"
        $newLines += "`tend"
        $patchCount++
        Write-Host "  - Added periodic logging in vaicom_loop()" -ForegroundColor Green
        continue
    }
    
    # Track when we exit vaicom_loop (next function or base.vaicom.config)
    if ($insideVaicomLoop -and ($line -match "^base\.vaicom\.config" -or $line -match "^function " -or $line -match "^local function ")) {
        $insideVaicomLoop = $false
    }
    
    # Patch: Add logging when RemoteInputs returns true (inside vaicom_loop)
    if ($line -match "^\s+if RemoteInputs\(\) then") {
        $newLines += $line
        $newLines += "`t`t`tlog.write('VAICOM.GUI', log.INFO, '[DEBUG] RemoteInputs() returned TRUE')  -- [VAICOM-DEBUG]"
        $patchCount++
        Write-Host "  - Added logging for RemoteInputs() success" -ForegroundColor Green
        continue
    }
    
    # Track RemoteInputs function
    if ($line -match "^function RemoteInputs\(\)") {
        $insideRemoteInputs = $true
        $newLines += $line
        continue
    }
    
    # Add logging when data received in RemoteInputs
    if ($insideRemoteInputs -and $line -match "^\s+base\.vaicom\.state\.rawcommand\s*=\s*datareadout\s*$") {
        $newLines += "`t`tlog.write('VAICOM.GUI', log.INFO, '[DEBUG] RemoteInputs RECEIVED: ' .. base.tostring(datareadout):sub(1, 200))  -- [VAICOM-DEBUG]"
        $newLines += $line
        $patchCount++
        Write-Host "  - Added logging for data reception in RemoteInputs()" -ForegroundColor Green
        continue
    }
    
    # Exit RemoteInputs function
    if ($insideRemoteInputs -and $line -match "^\s+return returnvalue\s*$") {
        $insideRemoteInputs = $false
    }
    
    # Track init.start function
    if ($line -match "^\s+start = function\(self\)") {
        $insideInitStart = $true
        $newLines += $line
        $newLines += "`t`tlog.write('VAICOM.GUI', log.INFO, '[DEBUG] vaicom.init.start() called')  -- [VAICOM-DEBUG]"
        $patchCount++
        Write-Host "  - Added logging for init.start()" -ForegroundColor Green
        continue
    }
    
    # Add logging after receiver socket is created AND log sender socket config
    if ($insideInitStart -and $line -match "socket\.try\(base\.vaicom\.receiver:settimeout") {
        $newLines += $line
        $newLines += "`t`tlog.write('VAICOM.GUI', log.INFO, '[DEBUG] Receiver socket bound to ' .. base.vaicom.config.receiveaddress .. ':' .. base.vaicom.config.receiveport)  -- [VAICOM-DEBUG]"
        $newLines += "`t`tlog.write('VAICOM.GUI', log.INFO, '[DEBUG] Sender socket configured to send to ' .. base.vaicom.config.sendaddress .. ':' .. base.vaicom.config.sendport)  -- [VAICOM-DEBUG]"
        $patchCount++
        Write-Host "  - Added logging for receiver and sender socket creation" -ForegroundColor Green
        continue
    }
    
    # Exit init.start on "end,"
    if ($insideInitStart -and $line -match "^end,\s*$") {
        $insideInitStart = $false
    }
    
    # Track ProcessRemoteCommand function
    if ($line -match "^function ProcessRemoteCommand\(\)") {
        $insideProcessRemote = $true
        $newLines += $line
        $newLines += "`tlog.write('VAICOM.GUI', log.INFO, '[DEBUG] ProcessRemoteCommand() called')  -- [VAICOM-DEBUG]"
        $patchCount++
        Write-Host "  - Added logging for ProcessRemoteCommand()" -ForegroundColor Green
        continue
    }
    
    # Add logging after message decode in ProcessRemoteCommand
    if ($insideProcessRemote -and $line -match "^\s+local clientmessage = base\.vaicom\.state\.activemessage") {
        $newLines += $line
        $newLines += "`tlog.write('VAICOM.GUI', log.INFO, '[DEBUG] Message type=' .. base.tostring(clientmessage.type) .. ' client=' .. base.tostring(clientmessage.client))  -- [VAICOM-DEBUG]"
        $patchCount++
        Write-Host "  - Added logging for decoded message" -ForegroundColor Green
        continue
    }
    
    # Add logging for requestupdate handling
    if ($insideProcessRemote -and $line -match "clientmessage\.type == base\.vaicom\.messagetype\.requestupdate") {
        $newLines += $line
        # Check next line for sendupdateall call
        if ($i + 1 -lt $lines.Count -and $lines[$i + 1] -match "base\.vaicom\.state\.sendupdateall\(\)") {
            $newLines += "`t`tlog.write('VAICOM.GUI', log.INFO, '[DEBUG] Handling requestupdate - calling sendupdateall()')  -- [VAICOM-DEBUG]"
            $patchCount++
            Write-Host "  - Added logging for requestupdate handling" -ForegroundColor Green
        }
        continue
    }
    
    # Exit ProcessRemoteCommand on next function
    if ($insideProcessRemote -and $line -match "^function " -and $line -notmatch "^function ProcessRemoteCommand") {
        $insideProcessRemote = $false
    }
    
    # Track sendupdateall function and add send logging
    if ($line -match "^\s+sendupdateall = function\(\)") {
        $insideSendUpdateAll = $true
        $newLines += $line
        continue
    }
    
    # Patch the send loop inside sendupdateall to add detailed logging
    if ($insideSendUpdateAll -and $line -match "^\s+for i= 1,11 do") {
        $newLines += "`t`t`t`tlog.write('VAICOM.GUI', log.INFO, '[DEBUG] sendupdateall: STARTING to send 11 chunks to ' .. base.vaicom.config.sendaddress .. ':' .. base.vaicom.config.sendport)  -- [VAICOM-DEBUG]"
        $newLines += $line
        $patchCount++
        Write-Host "  - Added logging before sendupdateall loop" -ForegroundColor Green
        continue
    }
    
    # Wrap the socket.try send in pcall to catch errors
    if ($insideSendUpdateAll -and $line -match "^\s+socket\.try\(base\.vaicom\.sender:send\(JSON:encode\(sndtbl\)\)\)") {
        # Replace with wrapped version
        $newLines += "`t`t`t`t`tlocal encoded = JSON:encode(sndtbl)"
        $newLines += "`t`t`t`t`tlocal ok, err = pcall(function() socket.try(base.vaicom.sender:send(encoded)) end)"
        $newLines += "`t`t`t`t`tif ok then"
        $newLines += "`t`t`t`t`t`tlog.write('VAICOM.GUI', log.INFO, '[DEBUG] sendupdateall: SENT chunk ' .. i .. ' (' .. string.len(encoded) .. ' bytes)')  -- [VAICOM-DEBUG]"
        $newLines += "`t`t`t`t`telse"
        $newLines += "`t`t`t`t`t`tlog.write('VAICOM.GUI', log.ERROR, '[DEBUG] sendupdateall: FAILED chunk ' .. i .. ': ' .. tostring(err))  -- [VAICOM-DEBUG]"
        $newLines += "`t`t`t`t`tend"
        $patchCount++
        Write-Host "  - Wrapped socket.send with error handling and logging" -ForegroundColor Green
        continue
    }
    
    # Exit sendupdateall on end of function
    if ($insideSendUpdateAll -and $line -match "^\s+end,\s*$") {
        $insideSendUpdateAll = $false
    }
    
    # Default: keep line as-is
    $newLines += $line
}

# Write the file with Unix line endings for Lua compatibility
$output = $newLines -join "`n"
[System.IO.File]::WriteAllText($luaPath, $output)

Write-Host ""
if ($patchCount -gt 0) {
    Write-Host "Debug logging injected successfully! ($patchCount patches applied)" -ForegroundColor Green
    if ($logModuleInjected) {
        Write-Host "  - log module import added (required for log.write to work)" -ForegroundColor Cyan
    }
    Write-Host "Using log.write('VAICOM.GUI', log.INFO, ...) which outputs to dcs.log" -ForegroundColor Cyan
} else {
    Write-Host "WARNING: No patches were applied. The file structure may have changed." -ForegroundColor Red
    exit 1
}

Write-Host ""
Write-Host "Next steps:" -ForegroundColor Cyan
Write-Host "1. RESTART DCS World (must restart, not just load new mission)"
Write-Host "2. Enter a mission and get in an aircraft cockpit"
Write-Host "3. Run: cargo run -p naval-aviation-core --features scenario-yaml --bin vaicom-live-test -- --batch --timeout-ms 10000"
Write-Host "4. Check logs for VAICOM.GUI entries:"
Write-Host "   Get-Content 'C:\Users\ryumi\Saved Games\DCS.openbeta\Logs\dcs.log' -Tail 100 | Select-String 'VAICOM.GUI'"
Write-Host ""
Write-Host "To restore original file:" -ForegroundColor Yellow
Write-Host "   .\scripts\vaicom\restore-vaicom-original.ps1"
Write-Host "   (or manually: Copy-Item '$backupPath' '$luaPath' -Force)"
