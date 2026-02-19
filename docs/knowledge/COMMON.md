# Knowledge Hub

Development knowledge accumulated during Jarvis development. Each topic doc captures key
learnings, common pitfalls, and stable patterns confirmed across multiple sessions.

## Topic Docs

| Doc | What it covers |
|-----|---------------|
| [VR System](vr-system.md) | VR compositor, SHM protocol, OpenXR layer, VrBridge pipeline, widget layout |
| [Audio & PTT](audio-and-ptt.md) | CPAL capture, PTT bridge, audio streaming protocol, xAI Realtime API |
| [VAICOM & DCS Integration](vaicom-and-dcs.md) | VAICOM PRO protocol, state assembly, radio gating, DCS-BIOS telemetry |
| [Jester RIO](jester-rio.md) | Jester command sequences, intent matching, state awareness, AIRIO integration |
| [Launcher, Settings & Toolchain](launcher-and-toolchain.md) | Tauri 2 patterns, config registry, app data dirs, CI caching, rust-lld, doc validation |

## Quick Reference

### Ports

| Port | Service | Direction |
|------|---------|-----------|
| 7200 | Core WebSocket (IPC) | Agent ↔ Core |
| 7201 | Core HTTP REST API | Client → Core |
| 7210 | Agent Service WebSocket | Core → Agent |
| 8080 | Agent Service Audio WebSocket | Launcher → Agent |
| 44100 | DCS Lua TCP | Core ↔ DCS |
| 5010 | DCS-BIOS UDP multicast (239.255.50.10) | DCS → Core |
| 33491 | VAICOM commands | Core → VAICOM |
| 33492 | VAICOM state | VAICOM → Core |
| 44111 | VAICOM events | VAICOM → Core |

### Key Source Paths

| What | Where |
|------|-------|
| Tauri backend (Rust) | `src/ui-desktop/` |
| Core domain logic | `src/core/` |
| Config registry | `src/core/config_registry.rs` |
| App data path resolution | `src/core/paths.rs` |
| VAICOM adapter | `src/adapters/vaicom/` |
| VR bridge | `jarvis-vr/src/vr_bridge.rs` |
| VR compositor / SHM protocol | `vr-compositor/src/` |
| OpenXR layer (C++) | `openxr-layer/src/` |
| Launcher frontend (React) | `launcher/src/` |
| Agent Service (Node/TS) | `agent-service/src/` |
| Build/validation scripts | `scripts/` |
| JSON contract schemas | `contracts/` |

### Windows Toolchain

`rust-lld` is configured in `.cargo/config.toml` — **no VS Developer Shell required**:

```powershell
cargo build --workspace   # works from any terminal
```

Fallback (rare): see `AGENTS.md` for `vswhere.exe` + `Launch-VsDevShell.ps1` instructions.

### DCS Hook Environment

- GameGUI Lua has **no timer API** — use `socket.gettime()` for timestamps
- Limited Lua standard library in the DCS hook environment
- VAICOM Pro Application must **not** be running during live tests (Core replaces it)

### Testing Commands

```bash
cargo test --workspace          # all Rust tests
npm test                        # agent-service (in agent-service/)
npm run tauri dev               # launcher dev mode (in launcher/)
powershell scripts/run-ipc-smoke.ps1   # IPC smoke test
node scripts/validate-doc-paths.mjs   # check markdown link targets
node scripts/validate-doc-ports.mjs   # check port references vs source
```

## Operational Notes

### Port 7200 Conflict Behavior

Port `7200` is the canonical Core WebSocket entry point. The service **exits immediately** if
this port is occupied — it does not fall back to another port. This prevents unpredictable
behavior in the two-service (Core + Agent) ecosystem.

### Contract Violation Logging

Core logs detailed schema validation errors for malformed IPC messages. If an `AgentEnvelope`
fails validation against `contracts/` schemas, the error is logged with the full payload diff.
Check Core logs first when debugging "tool not found" or silent IPC failures.

### Port Conflict Detection on Startup

Core checks all required UDP/TCP ports (7200, 7201, 5010, 33491, 33492, 44100, 44111) at
startup. If any port is unavailable, the service fails immediately with a diagnostic message
identifying which port is blocked. Use `netstat -ano | findstr :<port>` on Windows to identify
the conflicting process.

## Related Docs

- [Architecture Overview](../arch/overview.md)
- [Getting Started](../getting-started.md)
- [VAICOM Integration](../vaicom/README.md)
- [Core-Agent IPC](../ipc/core-agent.md)
- [VR Overlay SHM](../ipc/vr-overlay-shmem.md)
- [Roadmap](../roadmap/README.md)
- [Documentation Standard](../../DOCUMENTATION.md)
