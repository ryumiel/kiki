# VR Overlay Shared Memory (vr-compositor)

## Purpose

Provide a low-latency, lock-free IPC path for VR overlays by publishing the latest **bitmap atlas** + **layout descriptor** to a Windows named shared memory block. This output is intended to be consumed by a VR renderer (planned: OpenXR API layer).

## Contract(s)

Authoritative contract artifacts:
- `contracts/vr-overlay-shmem.schema.json`

Generated consumer header (for C/C++):
- `vr-compositor/include/protocol.h`

## Message types (high-level)

This IPC is a shared-memory block (not JSON messages). It exposes three conceptual streams:

- `heartbeat`: monotonically increasing counter written by the producer
- `layout`: `LayoutDescriptor` published via a triple-buffer
- `atlas`: `AtlasSlot` published via a triple-buffer

## Sequences (examples)

### Producer publish

1. Producer renders widgets into an atlas.
2. Producer writes `AtlasSlot` into the atlas triple-buffer, then publishes.
3. Producer writes `LayoutDescriptor` into the layout triple-buffer, then publishes.
4. Producer updates `heartbeat`.

In the launcher, this is implemented by `jarvis-vr/src/vr_bridge.rs` using `vr_compositor::shmem::ShmProducer`. The Core broadcasts `OverlayPayload` events, the launcher forwards them to `jarvis-vr::VrOverlayHandle`, and the VR bridge renders widgets to the atlas and publishes to SHM.

### Consumer acquire

1. Consumer opens the shared memory mapping by name.
2. Consumer validates `magic` and `version` in `ShmHeader`.
3. Consumer acquires the latest published `AtlasSlot` and `LayoutDescriptor`.
4. Consumer submits the atlas texture + quads using the layout placements.

## Invariants & edge cases

- **SPSC only**: exactly one producer and one consumer are assumed.
- **Fail closed on mismatch**: if magic/version do not match, treat the mapping as invalid.
- **Producer restart**: mapping contents may be reset on producer start; consumers must tolerate sudden resets.
- **Heartbeat semantics**: heartbeat is a liveness signal only; it is not a timestamp.
