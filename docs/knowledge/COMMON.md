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
