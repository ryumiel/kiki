# kiki-vr-compositor

## Purpose

`kiki-vr-compositor` is a standalone Rust library for producing VR overlay visuals (subtitles, comm cards, checklists) as a bitmap atlas and publishing the latest atlas + layout via Windows named shared memory for consumption by a VR renderer (the current consumer is `openxr-layer/`).

This crate is intentionally **standalone** and does not depend on `kiki-core`. The desktop app hosts the bridge that maps `OverlayPayload` into `kiki-vr-compositor` widget types.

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
# Requires VrBridge (via desktop) to be publishing.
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

## Integration (Launcher via kiki-vr)

The desktop app does not use `kiki-vr-compositor` directly. Instead, the `kiki-vr` crate wraps `kiki-vr-compositor` and provides the runtime integration:

- Bridge: `kiki-vr/src/vr_bridge.rs` (maps `OverlayPayload` to `Box<dyn WidgetRenderer>`, renders the atlas, and publishes it to shared memory)
- Overlay: `kiki-vr/src/vr_overlay.rs` (high-level VrOverlay wrapper over VrBridge)
- Handle: `kiki-vr/src/handle.rs` (Send+Sync `VrOverlayHandle` — spawns dedicated thread)

Data flow: Core broadcasts `OverlayPayload` → Launcher subscribes and forwards to `VrOverlayHandle` (bounded `sync_channel(64)`) → dedicated thread calls `VrOverlay::update()` → `VrBridge` renders via `WidgetRenderer` trait objects to atlas and publishes via `ShmProducer` → OpenXR layer reads SHM. Earcon audio cues are dispatched at `overlay_rx.recv()` in `wiring.rs`.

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
