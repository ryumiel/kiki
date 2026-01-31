# Common Knowledge

Development lessons learned during Jarvis development.

## VAICOM PRO Integration

### Port Architecture
- **33491 (Command)**: Send commands to VAICOM
- **33492 (State)**: Receive state updates from VAICOM
- **44111 (Events)**: Receive radio/message events

### Why VAICOM Over Custom TCP
- Original plan: Custom TCP Lua hook on port 44100
- Switched to VAICOM PRO because:
  - Better DCS version compatibility
  - Maintained by active community
  - Includes Jester AIRIO integration
  - Handles DCS Lua environment restrictions

## Windows Development

### Rust Toolchain

The project uses `rust-lld` linker (configured in `.cargo/config.toml`), so **no VS Developer Shell is required**. Build from any terminal:

```powershell
cargo build -p naval-aviation-core
```

**Fallback**: If rust-lld fails (rare), use VS Developer PowerShell:
```powershell
$vsPath = & "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe" -latest -products * -requires Microsoft.Component.MSBuild -property installationPath
& "$vsPath\Common7\Tools\Launch-VsDevShell.ps1" -Arch amd64 -HostArch amd64 -SkipAutomaticLocation
```

### DCS Hook Environment
- GameGUI environment has NO timer API
- Use socket.gettime() for timestamps
- Limited Lua standard library

## Testing Approaches

### Mock Server
Location: core/src/vaicom/mock/
- StateEmitter: Simulates VAICOM state on port 33492
- CommandReceiver: Captures commands on port 33491

### Live Testing
Location: core/src/vaicom/live_test/
- Requires DCS with VAICOM Lua scripts installed
- VAICOM Pro Application must NOT be running (naval-aviation-core replaces it)
- Checks connection, command execution, event reception
- See [VAICOM Live Test Guide](../vaicom-live-test-guide.md) for step-by-step instructions

## VAICOM Pro Dynamic Patching Architecture (2026-01)

### Discovery Summary

VAICOM Pro uses a **dynamic patching system** that modifies DCS core scripts at runtime.

### How It Works

1. **When VAICOM Pro App (VoiceAttack plugin) launches:**
   - Patches DCS scripts by appending ~1500 lines of VAICOM Lua code to:
     - `C:\Program Files\Eagle Dynamics\DCS World OpenBeta\Scripts\UI\RadioCommandDialogPanel\RadioCommandDialogsPanel.lua`
     - Other core scripts (TabSheetBar.lua, speech.lua, etc.)
   - Binds UDP ports 33491, 33492, 44111
   - The patched Lua code adds `base.vaicom.*` namespace with state management, `sendupdateall()`, and protocol handling

2. **When VAICOM Pro App terminates:**
   - Reverts all patched scripts to vanilla DCS versions
   - Releases UDP ports

3. **The patched code enables:**
   - `RequestUpdate` command handling (`mission.player.requestupdate`)
   - State broadcasting via `sendupdateall()` (chunks 1-12 on port 33492)
   - Radio message interception and relay (port 44111)
   - AI comm menu automation

### Port Ownership

| Port | Owner When VAICOM Running | Owner When VAICOM Closed |
|------|---------------------------|--------------------------|
| 33491 | DCS (via Export.lua forward) | DCS (via Export.lua) |
| 33492 | **VAICOM Pro App** | Unbound |
| 33334 | DCS (RadioCommandDialogsPanel) | DCS (vanilla, no VAICOM handler) |
| 44111 | **VAICOM Pro App** | Unbound |

### Communication Flow

```
┌──────────────────┐         ┌─────────────────┐         ┌─────────────────┐
│  Client (Jarvis) │         │  VAICOM Pro App │         │      DCS        │
│                  │         │  (VoiceAttack)  │         │  (Patched Lua)  │
└────────┬─────────┘         └────────┬────────┘         └────────┬────────┘
         │                            │                           │
         │ RequestUpdate ──────────►  │                           │
         │    (33491)                 │  Forward ───────────────► │
         │                            │   (33334)                 │
         │                            │                           │
         │                            │  ◄─── sendupdateall() ────│
         │                            │        (chunks 1-12)      │
         │  ◄──── State Chunks ───────│                           │
         │         (33492)            │                           │
```

### Implications for naval-aviation-core

**Problem:** naval-aviation-core is designed to **replace** VAICOM Pro App, but:
- VAICOM Pro App must be running to patch DCS scripts
- VAICOM Pro App holds ports 33492/44111 that naval-aviation-core needs

**Current workaround options:**
1. **Persistent patching**: Modify VAICOM Pro to leave scripts patched when closed
2. **Standalone patcher**: Create a tool that applies VAICOM patches without running the app
3. **Manual patching**: Copy patched scripts while VAICOM is running, use those as permanent install

### vaicom-patcher Tool

The `vaicom-patcher` binary solves the patching problem by applying VAICOM Lua patches persistently to DCS without requiring the VAICOM Pro App to be running.

**Prerequisites:**
- Clone VAICOM-Community repo: `git clone https://github.com/VAICOM/VAICOM-Community D:\workspace\VAICOM-Community`
- DCS World must NOT be running when patching

**Usage:**

```powershell
# Check current patch status
cargo run --bin vaicom-patcher -- status

# Apply VAICOM patches (persistent)
cargo run --bin vaicom-patcher -- apply

# Revert to vanilla DCS
cargo run --bin vaicom-patcher -- revert

# Dry run (see what would happen without modifying files)
cargo run --bin vaicom-patcher -- --dry-run apply

# Verbose output with custom paths
cargo run --bin vaicom-patcher -- -v \
  --dcs-root "C:\Program Files\Eagle Dynamics\DCS World OpenBeta" \
  --saved-games "C:\Users\ryumi\Saved Games\DCS.openbeta" \
  --vaicom-source "D:\workspace\VAICOM-Community" \
  apply
```

**Files Patched:**

| File | Location | Operation |
|------|----------|-----------|
| RadioCommandDialogsPanel.lua | DCS Root | Append |
| TabSheetBar.lua | DCS Root | Append |
| speech.lua | DCS Root | Append |
| common.lua | DCS Root | Append |
| gameMessages.lua | DCS Root | Replace |
| Export.lua | Saved Games | Append |
| VAICOMPRO.export.lua | Saved Games | Replace |

**Workflow for Testing:**

1. Close DCS and VAICOM Pro App
2. Run `vaicom-patcher apply` to patch DCS persistently
3. Start DCS (patches remain active)
4. Run `vaicom-live-test` - naval-aviation-core can now communicate with DCS directly
5. When done testing, run `vaicom-patcher revert` to restore vanilla DCS

### Verification Commands

Check if scripts are patched:
```powershell
Select-String -Path "C:\Program Files\Eagle Dynamics\DCS World OpenBeta\Scripts\UI\RadioCommandDialogPanel\RadioCommandDialogsPanel.lua" -Pattern "vaicom"
```

Check port ownership:
```powershell
Get-NetUDPEndpoint -LocalPort 33491,33492,44111 | Select-Object LocalAddress, LocalPort, OwningProcess
```

### Key Source Files (VAICOM-Community repo)

| File | Purpose |
|------|---------|
| `VAICOM/Resources/Files/Append.Core.RadioCommandDialogsPanel.lua` | Main protocol handler, `sendupdateall()`, state management |
| `VAICOM/Resources/Files/Append.Core.VAICOMPRO.export.lua` | Export environment hooks |
| `VAICOM/Resources/Files/Orig.Core.RadioCommandDialogsPanel.lua` | Vanilla backup for revert |

---

## Debugging Third-Party Protocol Integrations

### Case Study: VAICOM RequestUpdate Type Mismatch (2026-01)

**Symptom:** `vaicom-live-test` received no data from DCS despite:
- UDP ports bound correctly (33491, 33492, 44111)
- VAICOM Pro Application working fine when running
- DCS running with VAICOM Lua script installed

**Initial Wrong Hypothesis:** "The Lua script isn't installed" — This was incorrect. The real app worked, proving the script was fine.

**Root Cause:** JSON message type string mismatch.
- We sent: `"missiondata.request"`
- DCS expected: `"mission.player.requestupdate"`

The DCS Lua code has a simple string comparison:
```lua
if clientmessage.type == base.vaicom.messagetype.requestupdate then
    base.vaicom.state.sendupdateall()  -- Never called because our type didn't match
end
```

**Fix:** One-line change in `core/src/vaicom/protocol.rs`:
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

### Debugging Checklist for Protocol Issues

When integrating with third-party UDP/TCP protocols:

- [ ] **Prove the protocol works** — Run the official app, confirm data flows
- [ ] **Compare exact bytes/strings** — Wireshark or logging to see what the official app sends
- [ ] **Read receiver code** — What exact strings/values does it check for?
- [ ] **Check all string constants** — `serde(rename)`, JSON keys, enum variants, magic strings
- [ ] **Test incrementally** — Send simplest possible message first, add complexity later
- [ ] **Don't trust documentation** — Source code is the ground truth

