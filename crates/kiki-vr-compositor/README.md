# kiki-vr-compositor

## Purpose

`kiki-vr-compositor` is a standalone Rust library for producing VR overlay visuals (subtitles, comm cards, checklists) as a bitmap atlas and publishing the latest atlas + layout via Windows named shared memory for consumption by a VR renderer (the current consumer is `openxr-layer/`).

This crate is intentionally **standalone** and does not depend on `kiki-core`.
The Windows worker in [kiki-vr](../kiki-vr/README.md) maps Integration's
`OverlayPayload` messages into compositor widgets for desktop and headless hosts.

The Windows Direct2D renderer produces encoded, premultiplied BGRA pixels;
atlas packing exchanges red/blue into RGBA without changing alpha. Its optional
shape overlay preserves that premultiplication. The headless renderer keeps its
existing straight-alpha representation. The Windows preview and OpenXR upload
interpret the native representation at their own rendering boundaries; see the
[OpenXR upload guide](../../openxr-layer/README.md#swapchain-color-and-upload).

## Public API / Entry Points

### Library modules

- `kiki_vr_compositor::atlas` - DirectWrite/Direct2D text rendering into an RGBA atlas
- `kiki_vr_compositor::layout` - cylindrical layout (virtual cylinder placements)
- `kiki_vr_compositor::zone_layout` - 3x3 anchor zone logic and widget stacking
- `kiki_vr_compositor::theme` - visual styling (colors, fonts, transparency)
- `kiki_vr_compositor::config` - configuration types for zones and styles
- `kiki_vr_compositor::widgets` - widget types and `WidgetRenderer` trait for open-closed extensibility
- `kiki_vr_compositor::angular_sizing` - angular font sizing (arcminutes to pixels, FontSizePreset)
- `kiki_vr_compositor::protocol` - `#[repr(C)]` shared-memory structs and constants (layout + atlas)
- `kiki_vr_compositor::shmem` (Windows) - `ShmProducer`/`ShmConsumer` for named shared memory
- `kiki_vr_compositor::preview` - egui preview UI (2D atlas view + 3D cylindrical simulation)

### Binaries

- Preview window: `cargo run -p kiki-vr-compositor --bin preview`

## Contracts

- Shared memory protocol contract: `contracts/vr-overlay-shmem.schema.json`
- Consumer-facing C header: `openxr-layer/include/protocol.h`

## Quickstart

```powershell
# Build and run tests
cargo test -p kiki-vr-compositor

# Launch preview in SHM consumer mode by default on Windows.
# Requires a running kiki-vr producer for live frames.
# If the SHM mapping opens but no frame is published yet, the UI shows
# "Waiting for VR overlay producer...".
# If Windows cannot open the SHM mapping, or when running on non-Windows,
# preview falls back to standalone mode with the same optional --config handling.
cargo run -p kiki-vr-compositor --bin preview

# Launch preview in standalone mode (local atlas build)
cargo run -p kiki-vr-compositor --bin preview -- --standalone

# Preview saved VR overlay config with realistic mock content
cargo run -p kiki-vr-compositor --bin preview -- --standalone --config path/to/settings.json
# On non-Windows hosts, the default fallback also honors --config.
cargo run -p kiki-vr-compositor --bin preview -- --config path/to/settings.json
```

## Integration via kiki-vr

Integration forwards visuals to `VrOverlayHandle`. On the worker thread,
[`VrBridge`](../kiki-vr/src/vr_bridge.rs) renders widgets into the atlas and
publishes the atlas and layout through `ShmProducer` for the OpenXR layer.
Integration handles earcons separately from
[visual delivery](../../docs/arch/vr-system.md#8-overlay-channel-ownership).

## Architecture

See [architecture.md](architecture.md).

## Testing

```powershell
# Unit + integration tests
cargo test -p kiki-vr-compositor

# Integration test only
cargo test -p kiki-vr-compositor --test integration
```

See [tests/README.md](tests/README.md).
