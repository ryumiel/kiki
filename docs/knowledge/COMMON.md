# Common Knowledge

Development lessons learned during Jarvis development.

## VAICOM PRO Integration

> **Full Documentation**: See [VAICOM Integration Docs](../vaicom/README.md) for comprehensive VAICOM PRO documentation including protocol architecture, patching, testing, and troubleshooting.

Quick reference:
- **Ports**: 33491 (commands), 33492 (state), 44111 (events)
- **Location**: `src/adapters/vaicom/`
- **Tools**: `vaicom-patcher` binary, `vaicom-live-test` binary (in `jarvis-utils`)

## Windows Development

### Rust Toolchain

The project uses `rust-lld` linker (configured in `.cargo/config.toml`), so **no VS Developer Shell is required**. Build from any terminal:

```powershell
cargo build --workspace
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
Location: src/adapters/vaicom/mock/
- StateEmitter: Simulates VAICOM state on port 33492
- CommandReceiver: Captures commands on port 33491

### Live Testing
Location: jarvis-utils/src/live_test/
- Requires DCS with VAICOM Lua scripts installed
- VAICOM Pro Application must NOT be running (naval-aviation-core replaces it)
- Checks connection, command execution, event reception
- See [VAICOM Live Test Guide](../vaicom/testing/live-test-guide.md) for step-by-step instructions
