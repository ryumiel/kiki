# vr-compositor Architecture

## Data Flow

High-level goal: publish the latest VR overlay visual state as **(atlas pixels + layout)** over a lock-free shared memory block.

```
OverlayPayload (Core event)
  │
  ▼
Launcher VrBridge (src/ui-desktop/vr_bridge.rs)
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
VR renderer (planned: OpenXR API layer)
  - reads latest published atlas + layout
  - submits quads to the VR runtime
```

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

### 3) Cylindrical layout representation

- Layout output is expressed as a virtual cylinder placement (yaw + dimensions).
- The VR renderer can approximate curvature by slicing the quad (`slice_count`) and bending across yaw.

### 4) Zone-based layout

- Widgets are grouped into one of 9 "anchor zones" (3x3 grid).
- Each zone has its own stacking rules (Top zones stack down; Bottom zones stack up).
- Layout is calculated relative to eye-level and user-defined cylinder radius.

## Failure Modes & Observability

- Consumer absent: producer still creates and writes shared memory.
- Producer restarts: shared memory is re-initialized (header and buffers reset).
- Version/magic mismatch: consumer must fail closed (treat data as invalid).

Primary verification is via unit tests and the preview app.
