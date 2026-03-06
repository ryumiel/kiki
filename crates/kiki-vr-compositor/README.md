# vr-compositor

## Purpose

`vr-compositor` is a standalone Rust library for producing VR overlay visuals (subtitles, comm cards, checklists) as a bitmap atlas and publishing the latest atlas + layout via Windows named shared memory for consumption by a VR renderer (planned: OpenXR API layer).

This crate is intentionally **standalone** and does not depend on `naval-aviation-core`. The launcher hosts the bridge that maps `OverlayPayload` into `vr-compositor` widget types.

## Public API / Entry Points

### Library modules

- `vr_compositor::atlas` - DirectWrite/Direct2D text rendering into an RGBA atlas
- `vr_compositor::layout` - cylindrical layout (virtual cylinder placements)
- `vr_compositor::zone_layout` - 3x3 anchor zone logic and widget stacking
- `vr_compositor::theme` - visual styling (colors, fonts, transparency)
- `vr_compositor::config` - configuration types for zones and styles
- `vr_compositor::widgets` - widget types and `WidgetRenderer` trait for open-closed extensibility
- `vr_compositor::angular_sizing` - angular font sizing (arcminutes to pixels, FontSizePreset)
- `vr_compositor::protocol` - `#[repr(C)]` shared-memory structs and constants (layout + atlas)
- `vr_compositor::shmem` (Windows) - `ShmProducer`/`ShmConsumer` for named shared memory
- `vr_compositor::preview` - egui preview UI (2D atlas view + 3D cylindrical simulation)

### Binaries

- Preview window: `cargo run -p vr-compositor --bin preview`

## Contracts

- Shared memory protocol contract: `contracts/vr-overlay-shmem.schema.json`
- C header for non-Rust consumers: `vr-compositor/include/protocol.h`

## Quickstart

```powershell
# Build and run tests
cargo test -p vr-compositor

# Launch preview in SHM consumer mode (default)
# Requires VrBridge (via launcher) to be publishing.
# Shows "Waiting for VR overlay producer..." if no producer is active.
cargo run -p vr-compositor --bin preview

# Launch preview in standalone mode (local atlas build)
cargo run -p vr-compositor --bin preview -- --standalone

# Preview saved VR overlay config with realistic mock content
# Writes to a separate SHM segment (Local\JarvisVROverlayConfigPreview)
cargo run -p vr-compositor --bin preview -- --config-preview --config path/to/settings.json
```

## Integration (Launcher via jarvis-vr)

The launcher does not use `vr-compositor` directly. Instead, the `jarvis-vr` crate wraps `vr-compositor` and provides the runtime integration:

- Bridge: `jarvis-vr/src/vr_bridge.rs` (maps `OverlayPayload` → `VrWidget`, renders atlas, publishes to SHM)
- Overlay: `jarvis-vr/src/vr_overlay.rs` (high-level VrOverlay wrapper over VrBridge)
- Handle: `jarvis-vr/src/handle.rs` (Send+Sync `VrOverlayHandle` — spawns dedicated thread)

Data flow: Core broadcasts `OverlayPayload` → Launcher subscribes and forwards to `VrOverlayHandle` (bounded `sync_channel(64)`) → dedicated thread calls `VrOverlay::update()` → `VrBridge` renders via `WidgetRenderer` trait objects to atlas and publishes via `ShmProducer` → OpenXR layer reads SHM. Earcon audio cues are dispatched at `overlay_rx.recv()` in `wiring.rs`.

## Architecture

See `vr-compositor/architecture.md`.

## Testing

```powershell
# Unit + integration tests
cargo test -p vr-compositor

# Integration test only
cargo test -p vr-compositor --test integration
```

See `vr-compositor/tests/README.md`.
