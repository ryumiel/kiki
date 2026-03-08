# Inter-Process Communication (IPC)

This directory contains documentation for the IPC and transport boundaries Kiki
uses to coordinate between its distributed components and external runtime
surfaces.

## Authoritative contracts

Schema and contract files in [contracts/](../../contracts/) are the source of truth.
Use these docs for behavior, sequencing, and integration guidance.

## Sub-modules

- [Core <-> Agent Service](core-agent.md): WebSocket command/control IPC with optional capability snapshots, plus related HTTP/SSE state-stream guidance.
- [Desktop -> Agent Audio](desktop-agent-audio.md): PTT-gated audio streaming with channel context, session metadata, and fallback-audio handoff.
- [VAICOM <-> DCS UDP](vaicom-dcs-udp.md): VAICOM transport ports, wire frames, state chunks, and event flow between Kiki and patched DCS Lua.
- [VR Overlay Shared Memory](vr-overlay-shmem.md): Windows named shared memory block for VR overlay atlas + layout (vr-compositor).

## Related interfaces

- Core HTTP/SSE endpoints and runtime behavior: [docs/arch/overview.md](../arch/overview.md)
- VAICOM comms-state architecture: [docs/arch/vaicom-comms-model.md](../arch/vaicom-comms-model.md)
- DCS Lua adapter implementation details: [crates/kiki-dcs/src/dcs_lua/](../../crates/kiki-dcs/src/dcs_lua/)
- Agent/Core audio binary frame quick reference: [Core-Agent IPC → Audio Response Streaming](core-agent.md#audio-response-streaming)
