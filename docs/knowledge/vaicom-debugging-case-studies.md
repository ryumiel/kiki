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

One-line change in `crates/kiki-dcs/src/vaicom/protocol.rs`:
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
Client (Kiki)                      DCS World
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

The following bindings describe the historical Core version in this case.
Current Core receives panel state and events through the
[producer bridge](../ipc/vaicom-dcs-udp.md#producer-bridge-transition).
Only standalone diagnostics need the legacy UDP outputs.

| Port | Process | Purpose |
|------|---------|---------|
| 33491 | DCS.exe | Export.lua receives client commands |
| 33334 | DCS.exe | RadioCommandDialogsPanel receives forwarded commands |
| 33492 | kiki-core | Received state chunks |
| 44111 | kiki-core | Received event broadcasts |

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
VAICOM.GUI (Main): [DEBUG] Message type=mission.player.requestupdate client=KIKI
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

Updated `crates/kiki-tools/src/live_test/checks/connection.rs`:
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

---

## Case Study: Mission Re-Entry Detection Failure (2026-02)

### Symptom

VAICOM state detection works perfectly on the first mission entry. However, if the pilot exits to the main menu and re-enters the same (or a different) mission, the system remains in "Ready Room" mode or fails to initialize properly. No state updates are processed despite DCS-BIOS telemetry flowing correctly.

### Root Cause

State variables in `crates/kiki-runtime/src/runtime/vaicom_task.rs` were not
being reset when a mission ended.

Specifically, `prev_mission_identity` retained the identity of the previous
mission. When re-entering the same mission, the state detection logic in
`crates/kiki-dcs/src/vaicom/state.rs` would compare the "new" mission identity
against the "old" one. Since they matched, it concluded no new mission had
started and skipped initialization.

```rust
// crates/kiki-dcs/src/vaicom/state.rs
pub fn detect_new_mission(prev: Option<&MissionIdentity>, current: &WorldModelSnapshot) -> bool {
    match prev {
        None => true, // Always true if no previous state
        Some(p) => {
            // If identity matches, returns false -> initialization skipped
            p.theatre != current.theatre || p.mission_name != current.mission_name
        }
    }
}
```

### Fix

Added an explicit state reset in the `MissionLifecycleEvent::MissionEnd`
handler in `crates/kiki-runtime/src/runtime/vaicom_task.rs`:

```rust
MissionLifecycleEvent::MissionEnd => {
    println!("[VAICOM] Mission ended");
    // ... emit event ...
    prev_mission_identity = None;
    current_state = None;
    in_ready_room_mode = true;
}
```

By setting `prev_mission_identity` to `None`, the next call to `detect_new_mission` returns `true` unconditionally, forcing a fresh initialization.

### Lessons Learned

1. **Lifecycle handlers must clean up ALL state** — Don't just log the event; ensure the system is ready for the next cycle.

2. **Compare against reference implementations** — The fix mirrors the VAICOM C# behavior where `EndMission()` resets the internal state object (`currentstate = new ServerState()`).

3. **Stateless logic requires stateful management** — The detection function was correct, but it relied on the caller to manage the "previous" state lifecycle correctly.

---

## Case Study: Jester PROXY Device Routing (2026-02)

### Symptom

Sending a "tune-radio" or "tune-tacan" command via the CLI or Voice Agent returned a success message, but the cockpit dials in the F-14 remained unchanged. DCS-BIOS confirmed no values were being updated.

### Root Cause

Commands were being sent to the wrong DCS device ID. We were sending all Jester-related commands to Device 62 (`JESTERAI`), but F-14 "SET" commands (used for radio and TACAN tuning) must be routed through Device 1 (`PROXY`).

**DCS Device Architecture for F-14**:
- **Device 62 (JESTERAI)**: Handles menu navigation (commands 3550-3725) and direct radar/crew interactions.
- **Device 1 (PROXY)**: Handles a special range of "SET" commands (10000-10099) that bypass the menu system to update internal RIO state directly.

DCS silently drops commands sent to the wrong device ID. There is no error message in `dcs.log` and no feedback to the caller.

### Fix

Introduced `PROXY_DEVICE_ID = 1` in `commands.rs` and updated all SET command call sites to use it.

```rust
// crates/kiki-dcs/src/vaicom/jester/commands.rs
pub const PROXY_DEVICE_ID: u32 = 1;
pub const JESTER_DEVICE_ID: u32 = 62;
```

Call sites (e.g., in `sequences.rs`) now differentiate based on command type:
```rust
CommandType::SetCommand { command, value } => {
    actions.push(DeviceAction {
        device: PROXY_DEVICE_ID, // Device 1
        command,
        value,
    });
}
```

### Lessons Learned

1. **Silent failure is the norm for DCS device routing** — If a command has no effect, verify the Device ID first.

2. **Read the actual module source** — Examining the F-14 `devices.lua` and `proxy_device.lua` (found in the DCS installation or VAICOM resources) is the only way to confirm exact device assignments.

3. **Device names can be misleading** — One might assume "Jester commands go to the Jester device," but the F-14 uses the Proxy device as a bridge for many AI-RIO interactions.

4. **Verify by ID, not by assumption** — Use PowerShell or a small Lua snippet to test a command against multiple device IDs if the documentation is unclear.

