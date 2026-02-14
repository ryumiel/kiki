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

# Launch preview window
cargo run -p vr-compositor --bin preview

# Launch preview with custom config (if available)
cargo run -p vr-compositor --bin preview -- --config path/to/settings.json
```

## Integration (Launcher)

- Bridge: `src/ui-desktop/vr_bridge.rs` (maps `OverlayPayload` -> `VrWidget`, publishes to shared memory)
- Wrapper: `src/ui-desktop/vr/overlay.rs`

The bridge is fully wired into the launcher event flow. Overlay payloads from the Agent Service flow through the Core runtime (`src/runtime.rs`) via broadcast channel to a dedicated thread hosting `VrOverlay`, which updates the VR bridge and publishes to shared memory for OpenXR layer consumption.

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
