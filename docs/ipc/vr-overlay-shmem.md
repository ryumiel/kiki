# VR Overlay Shared Memory (kiki-vr-compositor)

## Purpose

Provide a low-latency, lock-free IPC path for VR overlays by publishing the latest **bitmap atlas** + **layout descriptor** to a Windows named shared memory block. This output is intended to be consumed by a VR renderer (planned: OpenXR API layer).

## Contract(s)

Authoritative contract artifacts:
- [contracts/vr-overlay-shmem.schema.json](../../contracts/vr-overlay-shmem.schema.json)

Generated consumer header (for C/C++):
- [vr-compositor/include/protocol.h](../../crates/kiki-vr-compositor/include/protocol.h)

Schema/header definitions are authoritative. Prose in this document is behavioral guidance.

## Protocol Version 3

This document describes **Protocol Version 3** (active from Phase 2).

### Key Changes from v2

- **Version bump**: protocol version is `3`.
- **Bidirectional heartbeat**: `ShmHeader` now includes a `consumer_heartbeat` field (u64) written by the C++ OpenXR layer, enabling the producer to detect consumer liveness.
- **Header size**: `ShmHeader` is now 48 bytes (added `consumer_heartbeat` + `_pad` for alignment).
- **Health check**: `VrBridge` tracks consumer heartbeat changes with a 5-second staleness timeout, surfaced via `VrHealthStatus` in the System Health UI.

### Key Changes from v1 (retained in v2+)

- **Layout radius support**: layout includes cylinder radius semantics.
- **Placement semantics**: placement tuple semantics were updated for cylinder layout.
- **Radius sentinel**: `0.0` radius is treated as fallback/default behavior by consumers.

### Atomic Upgrade Policy

The shared memory protocol is strictly versioned and does not support backward compatibility between major versions. **All components** (VrBridge/Producer, Preview, OpenXR layer/Consumer) must be rebuilt against the same `protocol.rs` or `protocol.h` and deployed together. `ShmConsumer::open()` will reject version mismatches and treat the mapping as invalid.

## Message types (high-level)

This IPC is a shared-memory block (not JSON messages). It exposes three conceptual streams:

- `heartbeat`: monotonically increasing counter written by the producer
- `consumer_heartbeat`: monotonically increasing counter written by the consumer (OpenXR layer), used by the producer for liveness detection
- `layout`: `LayoutDescriptor` published via a triple-buffer
- `atlas`: `AtlasSlot` published via a triple-buffer

## Sequences (examples)

### Producer publish

1. Producer renders widgets into an atlas.
2. Producer writes `AtlasSlot` into the atlas triple-buffer, then publishes.
3. Producer writes `LayoutDescriptor` into the layout triple-buffer, then publishes.
4. Producer updates `heartbeat`.

In the desktop app, this is implemented by `kiki-vr/src/vr_bridge.rs` using `kiki-vr-compositor::shmem::ShmProducer`. The Core broadcasts `OverlayPayload` events, the desktop app forwards them to `kiki-vr::VrOverlayHandle`, and the VR bridge renders widgets to the atlas and publishes to SHM.

### Consumer acquire

1. Consumer opens the shared memory mapping by name.
2. Consumer validates `magic` and `version` in `ShmHeader`.
3. Consumer acquires the latest published `AtlasSlot` and `LayoutDescriptor`.
4. Consumer submits the atlas texture + quads using the layout placements.

## SHM Segment Names

| Segment | Name | Producer | Purpose |
|---------|------|----------|---------|
| Live | `Local\KikiVROverlay` | VrBridge | Real-time overlay during DCS session |
| Config preview | `Local\KikiVROverlayConfigPreview` | Preview binary (`--config-preview`) | Previews saved settings with mock content |

The config-preview segment uses the same protocol (v3) and layout format. It is isolated from the live segment so both can coexist without interference.

### Config preview sequence

1. Preview binary loads `settings.json` and builds a realistic mock atlas using the real widget rendering pipeline.
2. Preview creates `ShmProducer` on the config-preview segment, writes layout + atlas, bumps heartbeat.
3. Preview opens `ShmConsumer` on the same segment and enters the normal render loop.
4. Producer stays alive (in-process) for the window lifetime; SHM is released on exit.

## Invariants & edge cases

- **SPSC only**: exactly one producer and one consumer are assumed per segment.
- **Fail closed on mismatch**: if magic/version do not match, treat the mapping as invalid.
- **Producer restart**: mapping contents may be reset on producer start; consumers must tolerate sudden resets.
- **Heartbeat semantics**: heartbeat is a liveness signal only; it is not a timestamp.
- **Consumer heartbeat**: the OpenXR layer writes `consumer_heartbeat` each frame. The producer detects consumer death by tracking changes — if no change is observed for 5 seconds, the consumer is considered dead. This is surfaced in the System Health UI as "VR Overlay: connected / disconnected".
- **Config preview isolation**: the config-preview segment is independent of the live segment; running both simultaneously is safe.
