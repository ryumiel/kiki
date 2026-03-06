# Inter-Process Communication (IPC)

This directory contains documentation for the various IPC mechanisms used by Jarvis to coordinate between its distributed components.

## Authoritative contracts

Schema and contract files in [contracts/](../../contracts/) are the source of truth.
Use these docs for behavior, sequencing, and integration guidance.

## Sub-modules

- [Core <-> Agent Service](core-agent.md): High-speed WebSocket JSON protocol for tool execution, state sync, and telemetry.
- [Launcher -> Agent Audio](launcher-agent-audio.md): PTT-gated audio streaming with channel context.
- [VR Overlay Shared Memory](vr-overlay-shmem.md): Windows named shared memory block for VR overlay atlas + layout (vr-compositor).

## Related interfaces

- Core HTTP/SSE endpoints and runtime behavior: [docs/arch/overview.md](../arch/overview.md)
- DCS Lua adapter implementation details: [crates/kiki-dcs/src/dcs_lua/](../../crates/kiki-dcs/src/dcs_lua/)
- Agent/Core audio binary frame quick reference: [Core-Agent IPC → Audio Response Streaming](core-agent.md#audio-response-streaming)
