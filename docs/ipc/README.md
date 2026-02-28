# Inter-Process Communication (IPC)

This directory contains documentation for the various IPC mechanisms used by Jarvis to coordinate between its distributed components.

## Sub-modules

- [Core <-> Agent Service](core-agent.md): High-speed WebSocket JSON protocol for tool execution, state sync, and telemetry.
- [Launcher -> Agent Audio](launcher-agent-audio.md): PTT-gated audio streaming with channel context.
- [VR Overlay Shared Memory](vr-overlay-shmem.md): Windows named shared memory block for VR overlay atlas + layout (vr-compositor).
- **HTTP REST + SSE API** (port 7201): Core exposes `/health`, `/v1/state`, `/v1/command`, `/v1/stream` (SSE), `/v1/transcripts`, and `/v1/briefing` endpoints for system queries, command execution, and real-time state streaming.
- **DCS Lua TCP** (port 44100): TCP channel between a DCS export script and the Core runtime.
	- The Core connects as a TCP **client** to `127.0.0.1:44100` (DCS hosts the TCP server).
	- In current `vaicom_mode`, comm automation and Jester execution are performed via VAICOM UDP; the 44100 command path is legacy.
	- See `src/adapters/dcs_lua/`.
