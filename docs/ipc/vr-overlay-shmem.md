# VR Overlay Shared Memory (vr-compositor)

## Purpose

Provide a low-latency, lock-free IPC path for VR overlays by publishing the latest **bitmap atlas** + **layout descriptor** to a Windows named shared memory block. This output is intended to be consumed by a VR renderer (planned: OpenXR API layer).

## Contract(s)

Authoritative contract artifacts:
- `contracts/vr-overlay-shmem.schema.json`

Generated consumer header (for C/C++):
- `vr-compositor/include/protocol.h`

## Protocol Version 2

This document describes **Protocol Version 2** (active from Phase 21+).

### Key Changes from v1

- **Version bump**: `SHM_VERSION` is now `2`.
- **New Field**: `LayoutDescriptor` includes `cylinder_radius_m: f32` after `widget_count`.
- **Placement Semantics**: `cylinder_placement` array is now defined as `[yaw_rad, height_m, width_m, depth_m]`.
- **Radius Sentinel**: A `cylinder_radius_m` of `0.0` is treated as a sentinel; consumers (Preview, OpenXR layer) should fall back to a default of 1.5m.

### Atomic Upgrade Policy

The shared memory protocol is strictly versioned and does not support backward compatibility between major versions. **All components** (VrBridge/Producer, Preview, OpenXR layer/Consumer) must be rebuilt against the same `protocol.rs` or `protocol.h` and deployed together. `ShmConsumer::open()` will reject version mismatches and treat the mapping as invalid.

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
