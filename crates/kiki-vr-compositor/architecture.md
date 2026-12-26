# vr-compositor Architecture

## Data Flow

High-level goal: publish the latest VR overlay visual state as **(atlas pixels + layout)** over a lock-free shared memory block.

```
OverlayPayload (Core event)
  │
  ▼
kiki-vr VrBridge (kiki-vr/src/vr_bridge.rs)
  │  - fetch current VrSettings (zones, themes)
  │  - resolve widget -> ZoneConfig
  │  - compute layouts using zone_layout.rs
  │  - apply theme from theme.rs
  │  - render widget -> atlas
  ▼
Windows named shared memory (Local\KikiVROverlay)
  │  - 4 coherent frame slots (atlas + layout published as one unit)
  │  - seqlock-based slot commit markers
  ▼
Consumers
  ├─ Preview binary (default SHM mode, Preview reservation)
  │    - reads pre-computed layout + atlas from ShmConsumer
  └─ VR renderer (`openxr-layer/`, OpenXR reservation)
       - reads latest published atlas + layout
       - submits quads to the VR runtime
```

The Preview binary supports three mode families:

- **SHM consumer** (Windows default): reads live data from `Local\KikiVROverlay` published by VrBridge. If the SHM mapping opens but no frame is published yet, the UI waits for the producer.
- **Standalone fallback** (non-Windows default, or Windows SHM-open failure): builds a local atlas with sample data and no SHM dependency. The fallback honors optional `--config <path>` the same way explicit standalone mode does.
- **Explicit standalone/headless render** (`--standalone`, or `--headless --output <path>`): builds a local atlas from sample data or saved `settings.json` when `--config <path>` is supplied, then either shows the local preview or writes a PNG.

## Shared Memory Protocol

The shared memory block is defined by `src/protocol.rs` (`#[repr(C)]`), with a corresponding consumer header in `openxr-layer/include/protocol.h`.

Contract-first reference lives in `contracts/vr-overlay-shmem.schema.json`.

Key elements:
- `ShmHeader`: magic/version + `producer_session_id` + `latest_published_ref` + two fixed consumer reservation refs (`openxr_reservation_ref`, `preview_reservation_ref`)
- `FrameSlot`: seqlock pair (`write_seq_begin`/`write_seq_end`) + `frame_ref` + `frame_session_id` + inline `AtlasSlot` + `LayoutDescriptor` (atlas and layout published as one coherent unit)
- `LayoutDescriptor`: up to `MAX_WIDGETS` widget entries (UV rect + cylinder placement)
- `AtlasSlot`: atlas metadata + inline pixel buffer

## Key Design Decisions

### 1) Bitmap atlas

- Atlas size is fixed (`2048x2048`, RGBA8) to avoid allocation churn.
- Widgets are rendered via DirectWrite/Direct2D into an in-memory bitmap, then copied into the atlas.

### 2) Four-slot frame buffer with per-role reservations (Protocol v4)

- Producer never blocks: acquires a free slot, writes atlas + layout atomically under a seqlock, then publishes `latest_published_ref`.
- Two fixed consumer roles — **OpenXR** and **Preview** — each hold an independent reservation ref, preventing the producer from overwriting a slot that is actively being read.
- `producer_session_id` allows consumers to detect producer restarts (epoch tracking) and discard stale reservations.
- Live preview identifies the displayed frame by the validated snapshot's session ID and frame reference. A restarted producer can reuse the same reference. If validation fails, preview keeps the displayed pixels and both identifiers so it can retry on the next update.

### 3) Cylindrical layout representation (Protocol v4 / `SHM_VERSION = 4`)

- Layout output is expressed as a virtual cylinder placement: `[yaw_rad, height_m, width_m, depth_m]`.
- Layout descriptor includes `cylinder_radius_m` (meters) with a `0.0` sentinel for a 1.5m fallback.
- The VR renderer can approximate curvature by slicing the quad (`slice_count`) and bending across yaw.

### 4) Atomic Upgrade Policy

- The SHM protocol (now Version 4) requires all components to be synchronized.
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
