# VAICOM Patcher Architecture

This module-local note explains how the `patcher` support library persists the
VAICOM Lua changes Kiki needs without requiring the VAICOM Pro application to
own the runtime ports.

## Discovery Summary

VAICOM Pro uses a **dynamic patching system** that modifies DCS core scripts at runtime.

## How It Works

### 1. When VAICOM Pro App (VoiceAttack plugin) launches

- Patches DCS scripts by appending ~1500 lines of VAICOM Lua code to:
  - `C:\Program Files\Eagle Dynamics\DCS World OpenBeta\Scripts\UI\RadioCommandDialogPanel\RadioCommandDialogsPanel.lua`
  - Other core scripts (TabSheetBar.lua, speech.lua, etc.)
- Binds UDP ports 33491, 33492, 44111
- The patched Lua code adds `base.vaicom.*` namespace with state management, `sendupdateall()`, and protocol handling

### 2. When VAICOM Pro App terminates

- Reverts all patched scripts to vanilla DCS versions
- Releases UDP ports

### 3. The patched code enables

- `RequestUpdate` command handling (`mission.player.requestupdate`)
- State broadcasting via `sendupdateall()` (chunks 1-11 on port 33492)
- Radio message interception and relay (port 44111)
- AI comm menu automation

**Note**: Chunk 12 is defined but never sent—the loop is `for i=1,11 do`.

## Files Patched

| File | Location | Operation |
|------|----------|-----------|
| RadioCommandDialogsPanel.lua | DCS Root/Scripts/UI/RadioCommandDialogPanel/ | Append |
| TabSheetBar.lua | DCS Root/Scripts/UI/ | Append |
| speech.lua | DCS Root/Scripts/ | Append |
| common.lua | DCS Root/Scripts/ | Append |
| gameMessages.lua | DCS Root/Scripts/ | Replace |
| Export.lua | Saved Games/Scripts/ | Append |
| VAICOMPRO.export.lua | Saved Games/Scripts/ | Replace |

## Implications for Kiki

### Problem

Kiki is designed to **replace** the VAICOM Pro App, but:
- VAICOM Pro App must be running to patch DCS scripts
- VAICOM Pro App holds ports 33492/44111 that Kiki needs

### Solution: vaicom-patcher

The `vaicom-patcher` binary solves this by applying VAICOM Lua patches **persistently** to DCS without requiring the VAICOM Pro App to be running.

See [docs/tools/vaicom-patcher-cli.md](../../../../docs/tools/vaicom-patcher-cli.md) for usage.

## Key Source Files (VAICOM-Community repo)

| File | Purpose |
|------|---------|
| `VAICOM/Resources/Files/Append.Core.RadioCommandDialogsPanel.lua` | Main protocol handler, `sendupdateall()`, state management |
| `VAICOM/Resources/Files/Append.Core.VAICOMPRO.export.lua` | Export environment hooks |
| `VAICOM/Resources/Files/Orig.Core.RadioCommandDialogsPanel.lua` | Vanilla backup for revert |
