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

### VS Developer Shell
On Windows, Git's link.exe can conflict with MSVC linker. Use VS Dev Shell for Rust builds to avoid these conflicts.

Locate VS with `vswhere` and launch:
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
- Requires VAICOM PRO running
- Checks connection, command execution, event reception
