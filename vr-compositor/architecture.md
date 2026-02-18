# vr-compositor Architecture

## Data Flow

High-level goal: publish the latest VR overlay visual state as **(atlas pixels + layout)** over a lock-free shared memory block.

```
OverlayPayload (Core event)
  │
  ▼
jarvis-vr VrBridge (jarvis-vr/src/vr_bridge.rs)
  │  - fetch current VrSettings (zones, themes)
  │  - resolve widget -> ZoneConfig
  │  - compute layouts using zone_layout.rs
  │  - apply theme from theme.rs
  │  - render widget -> atlas
  ▼
Windows named shared memory (Local\JarvisVROverlay)
  │  - triple-buffered atlas slot
  │  - triple-buffered layout slot
  ▼
Consumers
  ├─ Preview binary (default SHM mode)
  │    - reads pre-computed layout + atlas from ShmConsumer
  └─ VR renderer (planned: OpenXR API layer)
       - reads latest published atlas + layout
       - submits quads to the VR runtime
```

The Preview binary supports three modes:

- **SHM consumer** (default): reads live data from `Local\JarvisVROverlay` published by VrBridge.
- **Standalone** (`--standalone`): builds a local atlas with sample data, no SHM dependency.
- **Config preview** (`--config-preview --config <path>`): loads saved `settings.json`, renders realistic mock content using the real widget pipeline (DirectWrite/Direct2D), writes to a separate SHM segment (`Local\JarvisVROverlayConfigPreview`), then consumes it in the same process. The producer is kept alive for the window lifetime. This mode never conflicts with a live VrBridge session.

## Shared Memory Protocol

The shared memory block is defined by `vr-compositor/src/protocol.rs` (`#[repr(C)]`), with a generated C header at `vr-compositor/include/protocol.h`.

Contract-first reference lives in `contracts/vr-overlay-shmem.schema.json`.

Key elements:
- `ShmHeader`: magic/version + heartbeat + triple-buffer index metadata
- `TripleBuffer<T>`: 3-slot lock-free SPSC buffer (producer publishes; consumer acquires)
- `LayoutDescriptor`: up to `MAX_WIDGETS` widget entries (UV rect + cylinder placement)
- `AtlasSlot`: atlas metadata + inline pixel buffer

## Key Design Decisions

### 1) Bitmap atlas

- Atlas size is fixed (`2048x2048`, RGBA8) to avoid allocation churn.
- Widgets are rendered via DirectWrite/Direct2D into an in-memory bitmap, then copied into the atlas.

### 2) Triple-buffering (lock-free SPSC)

- Producer never blocks.
- Consumer always gets the most recently published slot.
- The protocol assumes **single producer** and **single consumer**.

### 3) Cylindrical layout representation (Protocol v2)

- Layout output is expressed as a virtual cylinder placement: `[yaw_rad, height_m, width_m, depth_m]`.
- Layout descriptor includes `cylinder_radius_m` (meters) with a `0.0` sentinel for a 1.5m fallback.
- The VR renderer can approximate curvature by slicing the quad (`slice_count`) and bending across yaw.

### 4) Atomic Upgrade Policy

- The SHM protocol (now Version 2) requires all components to be synchronized.
- No backward compatibility is provided between major protocol versions.
- If a consumer detects a version mismatch in `ShmHeader`, it must fail closed and treat the data as invalid.

### 5) Zone-based layout

- Widgets are grouped into one of 9 "anchor zones" (3x3 grid).
- Each zone has its own stacking rules (Top zones stack down; Bottom zones stack up).
- Layout is calculated relative to eye-level and user-defined cylinder radius.

## Failure Modes & Observability

- Consumer absent: producer still creates and writes shared memory.
- Producer restarts: shared memory is re-initialized (header and buffers reset).
- Version/magic mismatch: consumer must fail closed (treat data as invalid).

Primary verification is via unit tests and the preview app.
