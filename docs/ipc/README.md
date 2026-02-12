# Inter-Process Communication (IPC)

This directory contains documentation for the various IPC mechanisms used by Jarvis to coordinate between its distributed components.

## Sub-modules

- [Core <-> Agent Service](core-agent.md): High-speed WebSocket JSON protocol for tool execution, state sync, and telemetry.
- [Launcher -> Agent Audio](launcher-agent-audio.md): PTT-gated audio streaming with channel context.
- [VR Overlay Shared Memory](vr-overlay-shmem.md): Windows named shared memory block for VR overlay atlas + layout (vr-compositor).
- **HTTP REST API** (port 7201): Core exposes `/health`, `/v1/state`, and `/v1/command` endpoints for system queries and command execution.
- **DCS Lua TCP** (port 44100): Bidirectional TCP socket for Lua script integration with the Core runtime.
