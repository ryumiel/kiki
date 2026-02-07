# Debugging Case Studies

Real-world debugging lessons from VAICOM protocol integration.

## Case Study: RequestUpdate Type Mismatch (2026-01)

### Symptom

`vaicom-live-test` received no data from DCS despite:
- UDP ports bound correctly (33491, 33492, 44111)
- VAICOM Pro Application working fine when running
- DCS running with VAICOM Lua script installed

### Initial Wrong Hypothesis

"The Lua script isn't installed" — This was incorrect. The real app worked, proving the script was fine.

### Root Cause

JSON message type string mismatch:
- We sent: `"missiondata.request"`
- DCS expected: `"mission.player.requestupdate"`

The DCS Lua code has a simple string comparison:
```lua
if clientmessage.type == base.vaicom.messagetype.requestupdate then
    base.vaicom.state.sendupdateall()  -- Never called because our type didn't match
end
```

### Fix

One-line change in `src/adapters/vaicom/protocol.rs`:
```rust
#[serde(rename = "mission.player.requestupdate")]  // was: "missiondata.request"
```

### Lessons Learned

1. **When the official app works but yours doesn't, the protocol is correct** — The infrastructure (ports, Lua scripts, network) is proven working. The bug is in YOUR code, not the environment.

2. **Check string constants first** — Protocol integrations often fail on simple string mismatches. Serde `rename` attributes, JSON field names, and message type constants are prime suspects.

3. **Get access to the source** — Having VAICOM Pro source code allowed us to find the exact expected string in minutes. Without it, we'd be guessing.

4. **Look at how the receiver parses, not just how you send** — Reading the Lua code showed exactly what string it expected:
   ```lua
   base.vaicom.messagetype.requestupdate = "mission.player.requestupdate"
   ```

5. **Beware of naming pattern assumptions** — We had `"missiondata.request"` which *looked* plausible based on other patterns like `"missiondata.update"`. But the actual protocol used a completely different pattern: `"mission.player.requestupdate"`.

---

## Debugging Checklist for Protocol Issues

When integrating with third-party UDP/TCP protocols:

- [ ] **Prove the protocol works** — Run the official app, confirm data flows
- [ ] **Compare exact bytes/strings** — Wireshark or logging to see what the official app sends
- [ ] **Read receiver code** — What exact strings/values does it check for?
- [ ] **Check all string constants** — `serde(rename)`, JSON keys, enum variants, magic strings
- [ ] **Test incrementally** — Send simplest possible message first, add complexity later
- [ ] **Don't trust documentation** — Source code is the ground truth

---

## Case Study: Internal UDP Relay Chain (2026-01, Ongoing)

### Symptom

After fixing the type mismatch (Case Study above), `vaicom-live-test` still receives no data:
- Export.lua logs: "Received data from client" ✅
- No response chunks arrive on port 33492 ❌
- DCS log shows no errors

### Communication Chain Analysis

VAICOM uses a **two-stage relay** architecture:

```
Client (Jarvis)                     DCS World
      │                                │
      │ RequestUpdate ─────────────► Export.lua (port 33491)
      │                                │
      │                                ▼ forward to 127.0.0.1:33334
      │                                │
      │                    RadioCommandDialogsPanel (port 33334)
      │                                │
      │                                ▼ processes, calls sendupdateall()
      │                                │
      │ ◄─────────────────── 11 chunks │ (port 33492)
```

### Key Files

| File | Environment | Role |
|------|-------------|------|
| `VAICOMPRO.export.lua` | Export (Saved Games) | Receives on 33491, forwards to 33334 |
| `RadioCommandDialogsPanel.lua` | GameGUI (Program Files) | Receives on 33334, sends chunks to 33492 |

### Conditions for RadioCommandDialogsPanel to Process

The `vaicom_loop()` function in RadioCommandDialogsPanel only processes messages when:

```lua
if base.vaicom and base.vaicom.receiver and data.initialized and data.pUnit then
    if RemoteInputs() then
        ProcessRemoteCommand()  -- Calls sendupdateall() for requestupdate
    end
end
```

**All conditions must be true:**
1. `base.vaicom` exists
2. `base.vaicom.receiver` socket is bound (created by `init.start()`)
3. `data.initialized == true` (radio panel initialized)
4. `data.pUnit ~= nil` (player is in cockpit of an aircraft)

### Hypotheses

1. **Receiver socket not bound** — `base.vaicom.init.start()` might not be called
2. **Player not in cockpit** — `data.pUnit` is nil when testing
3. **vaicom_loop not registered** — `Gui.AddUpdateCallback(vaicom_loop)` failed
4. **Internal forwarding failed** — Export.lua's `sendtoradio:send()` failed silently

### Debug Approach

Inject `base.print("[VAICOM-DEBUG] ...")` calls into RadioCommandDialogsPanel.lua at:
- `base.vaicom.init.start()` — confirm socket creation
- `vaicom_loop()` — confirm loop is running with valid conditions
- `RemoteInputs()` — confirm data reception from port 33334
- `ProcessRemoteCommand()` — confirm message decoding

See `scripts/inject-vaicom-debug.ps1` for the injection script.

### Port Binding Reference

When working correctly, `netstat` should show:

| Port | Process | Purpose |
|------|---------|---------|
| 33491 | DCS.exe | Export.lua receives client commands |
| 33334 | DCS.exe | RadioCommandDialogsPanel receives forwarded commands |
| 33492 | naval-aviation-core | We listen for state chunks |
| 44111 | naval-aviation-core | We listen for event broadcasts |

### Testing Commands

```powershell
# Check port bindings
netstat -ano | findstr "3349 33334 44111"

# Send to Export.lua (normal path)
scripts/test-vaicom-udp.ps1

# Send directly to RadioCommandDialogsPanel (bypass Export.lua)
scripts/test-vaicom-direct-33334.ps1

# Comprehensive debug test
scripts/vaicom-debug-test-runner.ps1
```

### Status

**RESOLVED** — See Case Study below for full resolution.

---

## Case Study: GUI Lua Logging and Chunk Count Mismatch (2026-02)

### Symptom

`vaicom-live-test` still times out after fixing the RequestUpdate type:
- Export.lua logs: "Forwarded 57 bytes to RadioCommandDialogsPanel (33334)" ✅
- No response chunks arrive on port 33492 ❌

### Debug Attempt 1: Inject base.print()

Added `base.print("[VAICOM-DEBUG] ...")` calls to RadioCommandDialogsPanel.lua using `scripts/inject-vaicom-debug.ps1`.

**Result**: No output in dcs.log despite patches being confirmed in the file.

### Root Cause Discovery 1: GUI Lua Uses log.write()

**`base.print()` does NOT output to dcs.log in the GUI Lua environment.**

DCS has multiple Lua environments:
- **Export environment** (Saved Games/Scripts/): Uses `log.write()` or `base.print()` → outputs to dcs.log
- **GUI environment** (Program Files/Scripts/UI/): `base.print()` is discarded silently

**Solution**: Use `log.write('VAICOM.GUI', log.INFO, msg)` for GUI Lua debugging.

**Critical Requirement**: The `log` module must be loaded first:
```lua
local log = base.require('log')  -- Must be loaded before using log.write()
```

The full module loading block in RadioCommandDialogsPanel.lua should include:
```lua
base.package.path  = base.package.path..";.\\LuaSocket\\?.lua;"
base.package.cpath = base.package.cpath..";.\\LuaSocket\\?.dll;"

local socket     = base.require('socket')
local JSON       = base.require('JSON')
local dcsoptions = base.require('optionsEditor')
local Gui        = base.require('dxgui')
local log        = base.require('log')  -- Required for log.write()
```

### After Fixing Logging

With `log.write()`, we finally saw the full flow:
```
VAICOM.GUI (Main): [DEBUG] vaicom.init.start() called
VAICOM.GUI (Main): [DEBUG] Receiver socket bound to 127.0.0.1:33334
VAICOM.GUI (Main): [DEBUG] vaicom_loop iter=1, receiver=true, init=true, pUnit=true
VAICOM.GUI (Main): [DEBUG] RemoteInputs RECEIVED: {"type":"mission.player.requestupdate"...}
VAICOM.GUI (Main): [DEBUG] RemoteInputs() returned TRUE
VAICOM.GUI (Main): [DEBUG] ProcessRemoteCommand() called
VAICOM.GUI (Main): [DEBUG] Message type=mission.player.requestupdate client=JARVIS
VAICOM.GUI (Main): [DEBUG] Handling requestupdate - calling sendupdateall()
```

Everything was working! But `vaicom-live-test` still failed.

### Root Cause Discovery 2: Chunk 12 Doesn't Exist

The Rust code was waiting for "Chunk 12" as a heartbeat indicator. But examining `sendupdateall()`:

```lua
-- RadioCommandDialogsPanel.lua
chunk[12] = {}  -- Defined but...

for i= 1,11 do  -- ...never sent! Loop is 1-11, not 1-12
    local sndtbl = chunk[i]
    ...
    socket.try(base.vaicom.sender:send(JSON:encode(sndtbl)))
end
```

**VAICOM only sends chunks 1-11.** Chunk 12 is defined in the table but the loop never sends it.

### Fix

Updated `jarvis-utils/src/live_test/checks/connection.rs`:
- Changed from waiting for non-existent Chunk 12
- Now tracks chunks 1-11 and succeeds when all are received
- Reports which chunks were received on timeout for diagnostics

### Lessons Learned

1. **DCS has multiple Lua environments with different logging mechanisms**
   - Export scripts: `log.write()` or `base.print()` works
   - GUI scripts: Only `log.write()` outputs to dcs.log
   
2. **Always load required modules before use**
   - `local log = base.require('log')` must be called before `log.write()`
   - Missing this will cause silent failures

3. **Don't assume protocol details from variable names**
   - `chunk[12]` existing doesn't mean chunk 12 is sent
   - Always trace actual execution, not just data structure definitions

4. **Read the actual loop bounds**
   - `for i=1,11 do` means 1 through 11, not 1 through 12
   - Off-by-one in protocol understanding is easy to miss

### Debugging Script

The injection script `scripts/inject-vaicom-debug.ps1`:
- Restores from backup first (ensures clean state)
- Uses `log.write('VAICOM.GUI', log.INFO, ...)` for output
- Adds logging at key points: init, loop, receive, process, send
- Requires admin privileges (editing Program Files)
- Requires DCS restart (file loaded at startup)
