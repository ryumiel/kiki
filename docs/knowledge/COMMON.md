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

