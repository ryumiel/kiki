# VAICOM Debugging Scripts

PowerShell utilities for debugging VAICOM PRO integration with DCS World. These scripts help diagnose communication issues between Kiki and VAICOM's Lua components.

## Prerequisites

- **DCS World** running with player in cockpit
- **VAICOM PRO** installed and active
- **PowerShell** (Windows)
- **Administrator privileges** for scripts that modify DCS files

## Scripts Overview

| Script | Admin? | Description |
|--------|--------|-------------|
| `inject-vaicom-debug.ps1` | Yes | Injects debug logging into RadioCommandDialogsPanel.lua |
| `restore-vaicom-original.ps1` | Yes | Restores original RadioCommandDialogsPanel.lua from backup |
| `vaicom-debug-test-runner.ps1` | No | Comprehensive debug test runner (coordinates all tests) |
| `check-ports.ps1` | No | Shows VAICOM UDP port bindings |
| `listen-vaicom-33492.ps1` | No | Listens for state chunks on port 33492 |
| `test-vaicom-udp.ps1` | No | Sends test request to VAICOM via Export.lua (port 33491) |
| `test-vaicom-direct-33334.ps1` | No | Sends test request directly to RadioCommandDialogsPanel |

## Quick Start

### 1. Inject Debug Logging (One-time Setup)

Run PowerShell **as Administrator**:

```powershell
cd D:\workspace\kiki
.\scripts\vaicom\inject-vaicom-debug.ps1
```

This injects `log.write()` calls into RadioCommandDialogsPanel.lua so you can see VAICOM activity in `dcs.log`.

**IMPORTANT**: Restart DCS World after injecting debug code.

### 2. Run Debug Test Suite

With DCS running and player in cockpit:

```powershell
.\scripts\vaicom\vaicom-debug-test-runner.ps1
```

This will:
1. Verify debug logging is injected
2. Check VAICOM port bindings (33491, 33334, 33492)
3. Check recent DCS log for VAICOM activity
4. Send test messages via Export.lua and directly
5. Report results

### 3. Check Debug Output

```powershell
Get-Content "$env:USERPROFILE\Saved Games\DCS.openbeta\Logs\dcs.log" -Tail 100 | Select-String "VAICOM"
```

## Script Details

### inject-vaicom-debug.ps1

Patches `RadioCommandDialogsPanel.lua` to add debug logging:

- **Injects log module import** (`local log = base.require('log')`) - Required for `log.write()` to work
- Logs vaicom_loop iterations (every 500 iterations)
- Logs RemoteInputs() data reception
- Logs ProcessRemoteCommand() activity
- Logs sendupdateall() chunk transmission with byte counts
- Wraps socket.send in pcall for error capture

Creates a backup at `RadioCommandDialogsPanel.lua.debug-backup` before patching.

> **Note**: Uses `.debug-backup` extension to avoid conflicts with `vaicom-patcher` which uses `.lua.bak`.

### restore-vaicom-original.ps1

Restores the original unpatched `RadioCommandDialogsPanel.lua` from backup. Use this:
- Before DCS updates (patches may conflict)
- When done debugging
- If DCS behaves unexpectedly after patching

### vaicom-debug-test-runner.ps1

All-in-one diagnostic tool that:
1. Checks if debug patches are applied
2. Verifies VAICOM ports are bound
3. Scans DCS log for recent activity
4. Sends test packets to both ports
5. Reports success/failure with actionable suggestions

```powershell
# Skip port check (faster)
.\scripts\vaicom\vaicom-debug-test-runner.ps1 -SkipPortCheck

# Custom timeout
.\scripts\vaicom\vaicom-debug-test-runner.ps1 -TimeoutMs 30000
```

### check-ports.ps1

Quick check of VAICOM UDP port bindings:

```powershell
.\scripts\vaicom\check-ports.ps1
```

Shows which processes have bound ports 33491, 33492, 33334, 44111.

### listen-vaicom-33492.ps1

Listens for VAICOM state chunks on port 33492:

```powershell
# Default: 10 second timeout
.\scripts\vaicom\listen-vaicom-33492.ps1

# Custom timeout
.\scripts\vaicom\listen-vaicom-33492.ps1 -TimeoutSeconds 30
```

Useful for verifying that VAICOM sends state chunks after a request.

### test-vaicom-udp.ps1

Sends a simple `requestupdate` message to port 33491 (via Export.lua relay):

```powershell
.\scripts\vaicom\test-vaicom-udp.ps1
```

### test-vaicom-direct-33334.ps1

Sends a `requestupdate` directly to RadioCommandDialogsPanel on port 33334, bypassing Export.lua:

```powershell
.\scripts\vaicom\test-vaicom-direct-33334.ps1
```

Useful for isolating whether the issue is in Export.lua or RadioCommandDialogsPanel.

## VAICOM Port Architecture

```
┌─────────────────────────────────────────────────────────────────┐
│                         DCS World                                │
│                                                                  │
│  ┌──────────────────┐              ┌───────────────────────────┐│
│  │   Export.lua     │   relay      │  RadioCommandDialogsPanel ││
│  │   (Scripting)    │─────────────>│  (GUI Lua)                ││
│  │                  │              │                           ││
│  │  UDP 33491 recv  │              │  UDP 33334 recv           ││
│  │  UDP 33492 send  │              │  UDP 33492 send           ││
│  └──────────────────┘              └───────────────────────────┘│
└─────────────────────────────────────────────────────────────────┘
         ▲                                      │
         │ Commands                             │ State Chunks
         │ (requestupdate, aicomms)             │ (cid 1-11)
         │                                      ▼
┌─────────────────────────────────────────────────────────────────┐
│                      Kiki (Rust)                              │
│                                                                  │
│  VaicomClient sends to 33491    VaicomState receives on 33492   │
└─────────────────────────────────────────────────────────────────┘
```

## Troubleshooting

### No debug output in dcs.log

1. Verify patches applied: `Get-Content "...\RadioCommandDialogsPanel.lua" | Select-String "VAICOM-DEBUG"`
2. **Restart DCS** after injecting (required!)
3. Ensure player is in cockpit (vaicom_loop requires `data.pUnit`)

### Port not bound

If `check-ports.ps1` shows port 33334 not bound:
- Player may not be in cockpit yet
- VAICOM may not be initialized
- DCS may need restart

### Chunks received but state parsing fails

Check the debug output for chunk format. See [VAICOM & DCS Integration Knowledge](../../docs/knowledge/vaicom-and-dcs.md) for field-proven parsing pitfalls and [VAICOM <-> DCS UDP](../../docs/ipc/vaicom-dcs-udp.md) for the current transport doc.

## Related Documentation

- [VAICOM & DCS Integration Knowledge](../../docs/knowledge/vaicom-and-dcs.md) - Practical integration notes and protocol pitfalls
- [VAICOM <-> DCS UDP](../../docs/ipc/vaicom-dcs-udp.md) - Current port and message-flow documentation
