# Common Knowledge

Development lessons learned during Jarvis development.

## VAICOM PRO Integration

### Port Architecture
- **33491 (Command)**: Send commands to VAICOM PRO
- **33492 (State)**: Receive state updates from VAICOM PRO  
- **44111 (Events)**: Receive radio and message events

### Why VAICOM Over Custom TCP
The original plan was a custom TCP Lua hook on port 44100. We switched to VAICOM PRO because:
- Better DCS version compatibility (VAICOM is actively maintained)
- Includes Jester AIRIO integration out of the box
- Handles DCS Lua environment restrictions gracefully
- Industry standard with community support

### Module Location
Implementation: `core/src/vaicom/`
- `mod.rs` - Port constants and main module
- `mock/` - Mock server for testing without DCS
- `live_test/` - Live test harness for real VAICOM validation

## Windows Development

### VS Developer Shell
On Windows, Git's link.exe can conflict with MSVC linker. Always use VS Developer Shell:

```powershell
$vsPath = & "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe" `
    -latest -products * -requires Microsoft.Component.MSBuild -property installationPath
& "$vsPath\Common7\Tools\Launch-VsDevShell.ps1" -Arch amd64 -HostArch amd64 -SkipAutomaticLocation
```

## DCS Hook Environment

### GameGUI Restrictions
The DCS hook runs in the `GameGUI` environment with significant limitations:
- **NO timer API**: `timer` is `nil` in this environment
- **Use socket.gettime()** for high-resolution timestamps instead
- Limited Lua standard library access
- No direct file I/O in some contexts

## Testing Approaches

### Mock Server
Location: `core/src/vaicom/mock/`
- **StateEmitter**: Simulates VAICOM state broadcasts on port 33492
- **CommandReceiver**: Captures and logs commands sent to port 33491
- Use for development without DCS running

### Live Testing
Location: `core/src/vaicom/live_test/`
- Requires VAICOM PRO running in DCS
- Validates actual command execution
- Tests event reception on port 44111
- Run with: `cargo test --features live-test` (or similar)

## Legacy Code Preservation

The original TCP Lua approach (port 44100) is preserved in:
- `scripts/dcs/deprecated/` - Old Lua hooks
- `docs/archive/phase-21*.md` - Original design docs

This preserves the design rationale while acknowledging the superseded implementation.
