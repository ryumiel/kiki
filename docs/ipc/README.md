# Inter-Process Communication (IPC)

This directory contains documentation for the IPC and transport boundaries Kiki
uses to coordinate between its distributed components and external runtime
surfaces.

## Authoritative contracts

Schema and contract files in [contracts/](../../contracts/) are the source of truth.
Use these docs for behavior, sequencing, and integration guidance.

## Sub-modules

| Document | Scope |
| --- | --- |
| [Spatial capture and vision](spatial.md) | Local stereo frames, spatial anchors and observation lifetime. |
| [Rio voice v3](rio-voice-v3.md) | Protected voice sessions, activity ownership, scoped Core relay and playback receipts. |
| [Rio voice v4](rio-voice-v4.md) | Candidate WebSocket admission, control ordering and binary PCM. |
| [Local Integration administration](integration-admin.md) | Local administration adapter, authorization and shared native state handoff. |
| [Rio local lifecycle](rio-local-lifecycle.md) | same-user standalone Rio status and confirmed Stop. |
| [Remote client](remote-client.md) | protected iPhone v3 setup, legacy TCP compatibility, and Mac/iOS qualification boundaries. |
| [Local native client](native-client.md) | Same-Mac native client transport, WebView controls and compatibility profiles. |
| [Core <-> Rio](core-rio.md) | WebSocket command/control IPC with optional capability snapshots, plus related HTTP/SSE state-stream guidance. |
| [Desktop -> Rio Audio](desktop-rio-audio.md) | PTT-gated audio streaming with channel context, session metadata, and fallback-audio handoff. |
| [VAICOM <-> DCS UDP](vaicom-dcs-udp.md) | VAICOM transport ports, wire frames, state chunks, and event flow between Kiki and patched DCS Lua. |
| [VR Overlay Shared Memory](vr-overlay-shmem.md) | Windows named shared memory block for VR overlay atlas + layout (vr-compositor). |

## Related interfaces

- Core HTTP/SSE endpoints and runtime behavior: [docs/arch/overview.md](../arch/overview.md)
- VAICOM comms-state architecture: [docs/arch/vaicom-comms-model.md](../arch/vaicom-comms-model.md)
- DCS Lua adapter implementation details: [crates/kiki-dcs/src/dcs_lua/](../../crates/kiki-dcs/src/dcs_lua/)
- Rio/Core audio binary frame quick reference: [Core-Rio IPC → Audio Streaming](core-rio.md#audio-streaming-dedicated-connection)
