# VR System

## Overview

The VR overlay system renders HUD widgets (subtitle, comms card, checklist) onto a virtual
cylinder inside DCS World using an OpenXR implicit API layer. The Rust compositor
(`crates/kiki-vr-compositor/`) owns atlas generation and shared-memory publishing; the C++ OpenXR layer
(`openxr-layer/`) reads that shared memory and injects textured quads into every `xrEndFrame`
call. The Tauri desktop runtime (`crates/kiki-vr/`) sits between Core events and the compositor,
translating `OverlayPayload` messages into zone-aware widget state.

This note complements the canonical protocol and architecture docs in [../ipc/vr-overlay-shmem.md](../ipc/vr-overlay-shmem.md) and [overview.md](overview.md), plus the supporting subsystem note [../../crates/kiki-vr/vr-widget-zone-layout.md](../../crates/kiki-vr/vr-widget-zone-layout.md) and [../../crates/kiki-vr-compositor/README.md](../../crates/kiki-vr-compositor/README.md). It keeps the implementation details, failure modes, and preview/settings patterns that would overload those canonical docs.

## Optional spatial capture

The [spatial runtime](../../crates/kiki-spatial/README.md) owns a separate
session mapping for stereo keyframes and observations. The D3D11 layer
downscales eligible scene images before release and associates them with the
projection at frame submission. A dedicated marker swapchain leaves HUD
atlas ownership unchanged. If a frame has no free layer slot, keep the HUD
and omit the marker. See [spatial IPC](../ipc/spatial.md).

## Key Learnings

### 1. Shared-Memory Protocol

The SHM segment `Local\KikiVROverlay` uses the four-slot frame buffer with per-role consumer
reservations defined as protocol v4; the publish and acquire steps are specified in
[../ipc/vr-overlay-shmem.md](../ipc/vr-overlay-shmem.md). Consumers store their frame
reservation into the shared header, which drives the mapping requirement below.

- **Critical**: the consumer must map with `FILE_MAP_ALL_ACCESS`, not `FILE_MAP_READ`. The
  consumer stores its frame reservation back into shared memory; a read-only mapping causes
  an access violation on the atomic store.
- Protocol v4 correctness fields use 64-bit atomics with sequentially consistent loads and
  stores. Volatile access is not synchronization. Consumer liveness is separate observability
  state; v4 has no acquisition heartbeat.
- Protocol structs must be `#[repr(C)]`; use `offset_of!` tests to catch ABI drift immediately.
  `WidgetEntry` is always 40 bytes; `LayoutDescriptor` is 1288 bytes (v2: added
  `cylinder_radius_m: f32` at offset 4). A compile-time size assertion lives in `protocol.rs`.
- Schema contract: `contracts/vr-overlay-shmem.schema.json`; IPC docs: `docs/ipc/vr-overlay-shmem.md`.
- Code: `crates/kiki-vr-compositor/src/shmem.rs`, `crates/kiki-vr-compositor/src/protocol.rs`

### 2. Atlas Generation and Shelf Packing

The atlas is always fully cleared and re-rendered on every state change (no incremental
reclamation). A shelf-packer (`cursor_x`, `cursor_y`, `shelf_height`, fixed gap) lays out
cards/checklists; `AtlasRect::default()` is a non-panicking out-of-space sentinel.

- Each widget is rendered into a temporary `IWICBitmap` (PBGRA/BGRA), then channel-swapped
  into the RGBA atlas. This keeps the DirectWrite/Direct2D/WIC pipeline linear.
- `IWICBitmapSource::CopyPixels` takes `&mut [u8]`; `IWICBitmapFrameEncode::WritePixels`
  takes `&[u8]` — no explicit buffer-size argument in windows 0.58 bindings.
- `windows = 0.58` coexists with `egui/eframe 0.33` without compile conflicts.
- Code: `crates/kiki-vr-compositor/src/atlas.rs`, `crates/kiki-vr-compositor/src/theme.rs`

### 3. Zone Layout and Cylinder Math

Widgets are placed on a 3×3 anchor grid mapped to cylindrical coordinates. `compute_layout()`
in `crates/kiki-vr-compositor/src/zone_layout.rs` is a pure function taking config and returning placement
structs.

- Clamp widget widths to `PI * radius` (half-cylinder arc) to prevent extreme tangent-slice
  yaw spans.
- `Quat::from_rotation_arc(Vec3::Z, -position.normalize())` orients tangent slices so normals
  point back to the cylinder center.
- MiddleLeft/MiddleRight use ×1.4 horizontal scale to match ±35° vs ±25° spread (design doc
  specifies this ratio).
- Stacking uses `HashMap<AnchorZone, ZoneState>` with per-zone vertical/horizontal cursors.
- Height scaling uses `radius_m / 1.5` so a 0.3m default height scales proportionally.
- Design doc: `crates/kiki-vr/vr-widget-zone-layout.md`

### 4. VrBridge Zone State and Full Re-Render

`VrBridge` (`crates/kiki-vr/src/vr_bridge.rs`) holds per-widget-kind `ZoneState` with FIFO
eviction and auto-dismiss. On every update it calls `full_render()`: clear atlas → render
widgets → compute zone placements → publish a coherent SHM frame when a slot is available.

- The borrow checker prevents simultaneous `&self` (zone iteration) + `&mut self` (atlas
  render). Fix: extract `render_widget_to_atlas(atlas, widget, style)` as a free function.
- `update_settings()` must mutate fields in-place; never reconstruct `ShmProducer` inside it
  (that would break the existing SHM segment handle).
- Latest-wins coalescing for `VrCommand::UpdateSettings`: drain the command queue, apply
  intermediate `Payload` messages immediately, call `update_settings()` once with the latest.
- Non-warning payloads are queued during DND phases (capacity 16) and replayed when the phase
  exits; warning widgets bypass the queue so critical alerts still render immediately.
- When DCS has been offline >5s (no `update()` call), `update_settings()` injects mock widgets
  from `crates/kiki-vr/src/mock_data.rs` to keep the preview meaningful.
- `VrOverlay` contains COM interfaces (`IWICImagingFactory`) which are `!Send`. Create it
  inside the spawned thread; only move `VrSettings` (Clone + Send) across the boundary.
- Code: `crates/kiki-vr/src/vr_bridge.rs`, `crates/kiki-vr/src/vr_overlay.rs`, `crates/kiki-vr/src/handle.rs`

### 5. VrCommand Channel and Tauri State

`VrOverlayHandle` uses `mpsc::SyncSender<VrCommand>` where `VrCommand` is either
`Payload(OverlayPayload)` or `UpdateSettings(VrSettings)`.

- The Runtime adapter owns the command handle and its forwarding tasks. Tauri
  registers the adapter in `VrHandleState` before starting the native overlay
  or opening forwarding. Headless native startup waits for Ready, and
  forwarding checks the application owner at each handoff.
- `update_vr_preview` Tauri command is `#[cfg(windows)]`-gated; non-Windows returns an error
  string. Two `#[cfg]` variants avoids needing `VrHandleState` type on non-Windows.
- `PreviewProcess(Mutex<Option<std::process::Child>>)` tracks the preview binary PID
  cross-platform.
- Code: `crates/kiki-desktop/src/main.rs` (VrHandleState, PreviewProcess),
  `crates/kiki-desktop/src/commands/vr.rs` (`update_vr_preview`)

The Windows Desktop and headless lifecycles own applied VR through this adapter.
Hiding the Desktop window preserves applied VR. Application Quit closes the
command channel before waiting for the worker thread and stops and joins the
phase, overlay, and earcon tasks. The application observes these results under
its Quit deadline. An expired wait leaves cleanup responsible for the worker.

### 6. Health diagnostics

`get_vr_health` reports observations, not proof that an OpenXR headset is rendering. The VR
worker records whether an initialized bridge completed a tick, receipt before zone filtering,
and successful coherent frame publication. The handle cache uses monotonic time: a worker
observation becomes stale at 5000 ms exactly, while receipt and publication remain historical
ages. Reads never refresh the sample.

Desktop views poll this command every two seconds and age a response locally so delayed, failed,
or hung polls cannot prolong freshness. Unavailable, stale, and unknown observations are visible
advisories. They do not block required pre-flight checks or Go Fly, but they prevent an “All
Systems Go” claim. Protocol v4 deliberately leaves consumer observation unknown; a publication
does not establish consumer life.

### 7. OpenXR Layer (C++/CMake)

The layer DLL implements `xrNegotiateLoaderApiLayerInterface` and intercepts `xrEndFrame` to
inject overlay quad layers in VIEW space.

- The [reader header](../../openxr-layer/src/shmem_reader.h) asserts that
  `std::atomic_ref<uint64_t>` is always lock-free; the
  [reader implementation](../../openxr-layer/src/shmem_reader.cpp) uses sequentially consistent
  access to protocol v4 synchronization fields.
- Protocol layout assertions live in the
  [Rust protocol](../../crates/kiki-vr-compositor/src/protocol.rs) and C++ reader header.
- MSVC `cl.exe` does not support `_Static_assert` in C mode without `/C11`. Use the
  `typedef char` trick: `typedef char size_check[(sizeof(S) == N) ? 1 : -1];`
- Follow the [header-generation configuration](../../crates/kiki-vr-compositor/cbindgen.toml)
  and canonical IPC document for bindings. Rust `AtomicU64` storage corresponds to the C++
  64-bit fields accessed through `atomic_ref`; preserve alignment and atomic ordering.
- Atlas upload in `xrEndFrame` follows: Acquire → Wait → `UpdateSubresource` → Release using
  session-resolved function pointers (not direct OpenXR imports, to avoid unresolved symbols).
- The combined-layer array is pre-allocated at session init (`maxLayerCount` bounded) so
  `xrEndFrame` never allocates at frame time.
- DCS detection: permissive check on `applicationName` AND executable filename via
  `GetModuleFileNameW`; gated by `std::atomic_bool g_active`.
- Installation: HKLM `SOFTWARE\Khronos\OpenXR\1\ApiLayers\Implicit` DWORD 0=enabled, 1=disabled.
- Build: `cmake --preset default && cmake --build --preset release` from `openxr-layer/`
- Code: `openxr-layer/src/layer.cpp`, `openxr-layer/src/overlay_renderer.cpp`,
  `openxr-layer/src/shmem_reader.h`

### 8. Overlay Channel Ownership

The internal `overlay_tx` broadcast channel carries `OverlayPayload` (not JSON strings). The
WS protocol layer handles JSON serialization/deserialization at the network boundary.

- VAICOM and DCS-Lua supply information. Today Core creates action cards and
  checklist output, while PTT can publish recognition subtitles directly.
- The radio message task only needs `overlay_tx.clone()` — no `CoreRuntime` write lock
  required. `broadcast::Sender` is Clone and its `send()` is O(1) non-blocking.
- Code: `crates/kiki-runtime/src/runtime/mod.rs` (overlay_tx, radio_message_tx)

**Earcon/overlay split:** Audio (earcon) and visual (overlay) feedback are independent
projections of PTT lifecycle events. A parallel `feedback_tx: broadcast::Sender<PttFeedbackEvent>`
channel carries semantic events (`RecognitionPartial`, `DispatchResult`, `Timeout`, `PressError`,
`Backpressure`) to the PTT earcon projector task in `wiring.rs`. The VR overlay forwarding task
subscribes to `overlay_tx` for visual forwarding only — `Subtitle` payloads produce no earcon.
Queued requests are silent on both the PTT and `CommsCard` paths. Synchronous completion
plays the confirmation earcon and rejection plays the blocked earcon. `Checklist` keeps its
separate confirmation earcon via `overlay_tx`.
Code: `crates/kiki-runtime/src/ptt/feedback_event.rs`, `crates/kiki-runtime/src/wiring.rs`.

#### Feedback transition checks

The [client feedback rules](ui-observability.md#live-input-and-action-feedback)
move sound first. Then Windows Integration takes over card, subtitle and
checklist creation using the same live decisions and original content.
Retire each old publisher when its replacement starts. Integration chooses
text, color and requested duration. The VR forwarder only forwards the
chosen visuals. `kiki-vr` manages widget placement, expiry and rendering,
and the OpenXR layer composites the published shared-memory frame.

- Compare captured payloads before and after the move. Preserve one card
  for each admission, completion or rejection that already produces a card.
  For the [early rejections](ui-observability.md#migration-checks), expect
  zero cards in #1266 and one card with the reason in #1268, with one
  rejection sound at both stages when effects are enabled. Check recognition
  and radio subtitles, priority and suppression. A checklist keeps its own
  widget without an extra generic card. Count identical audio plays across
  the switch even when VR is disabled.
- Also drive automatic checklist start and progress from telemetry without
  a tool request. Integration must use the engine's state changes directly.
  With outputs enabled, expect one widget update and one dedicated cue per
  changed checklist display, with no generic card or extra subtitle.
  Introduce an evidence mismatch on an unchanged step. Expect one warning
  subtitle, no extra widget or sound, and no repeat while the same mismatch
  persists. Compare these counts on both sides of the switch.
- On Windows desktop Integration, start with VR enabled and Frontend absent.
  Apply settings to the existing worker. Attach, quit and reconnect Frontend,
  then open and close Settings. Verify continuous ordinary output from one
  producer until host shutdown and none afterward.
- Run Windows headless separately with VR enabled in its configuration.
  Verify one producer after Ready and none after shutdown. Repeat with
  changed settings and check that the existing host adapter and renderer
  use the new configuration. Test worker updates through `VrCommand::UpdateSettings`
  independently of the desktop UI.
- On desktop Integration, exercise both [settings previews](#9-vr-preview-and-config). The desktop
  window uses standalone samples. The headset demo borrows the existing
  worker and XR path. Revocation removes the demo while flight output
  continues. Neither preview starts another live producer or XR session.
  Follow the [settings lifecycle](../specs/application-roles-and-lifecycle.md)
  for lease and draft handling.
- A mock sink proves payload counts. Inspect coherent frame publication
  separately against the [shared-memory contract](../ipc/vr-overlay-shmem.md).
  Only a headset check establishes visible composition.

### 9. VR Preview and Config

Windows Integration hosts the standalone renderer for its Settings view.
The [temporary settings session](../ipc/integration-admin.md#temporary-resources-and-lifecycle)
owns the lease and retains the renderer's Windows job through confirmed retirement.
The draft uses the same font, padding and color mapping as flight. The sample
atlas and cylindrical layout do not represent flight timing or stacking limits,
suppression phases, earcons, border color or accessibility settings.

The developer CLI remains available independently of Settings.
The preview binary (`crates/kiki-vr-compositor/src/bin/preview.rs`) has a Windows SHM-first default:
it reads live data from `Local\KikiVROverlay` when the mapping opens, shows a waiting state when no
frame has been published yet, and falls back to standalone preview if the mapping cannot be opened.
Non-Windows hosts use the same standalone fallback by default. Explicit `--standalone` keeps the
preview local, and `--headless --output <path>` exports a PNG. The fallback and explicit standalone
paths both honor optional `--config <path>`. The `--config-preview` mode was removed; unified to the
single `KikiVROverlay` SHM segment.

- Developer config-driven path: JSON → `SettingsFile` → `VrPreviewConfig` → `StyleConfig` via
  `ThemePreset + StyleOverrides` → `render_*_styled()` → `compute_zone_placements()`.
- Renderer code lives in `crates/kiki-vr-compositor/src/bin/preview.rs` and
  `crates/kiki-vr-compositor/src/config.rs`.

### 10. Overlay Profiles

`kiki-vr` exposes four named overlay profiles through `crates/kiki-vr/src/vr_profiles.rs`:
`Minimal`, `Standard`, `Full HUD`, and `Custom`.

- Profiles primarily change widget density, enabled zones, and default dismissal behavior.
- Applying a built-in profile preserves the user's `theme_preset`, geometry, safe-zone, and
  `style_overrides` fields so aesthetic choices survive profile switches.
- `Custom` returns the current `VrSettings` unchanged and represents the user-authored layout.
- The desktop VR command adapter exposes these through `list_vr_profiles`,
  `get_active_vr_profile`, and `apply_vr_profile`.
- Code: `crates/kiki-vr/src/vr_profiles.rs`, `crates/kiki-desktop/src/commands/vr.rs`,
  `desktop/src/core/vrApi.ts`

## Common Pitfalls

1. **Read-only SHM mapping** — always use `FILE_MAP_ALL_ACCESS` for the shared-memory consumer
   because it writes its frame reservation back to shared memory. Read-only mapping causes a segfault
   on the atomic store, not a clean error.

2. **COM objects are `!Send`** — never move `VrOverlay` or any `IWICImagingFactory` handle
   across threads. Create inside the worker thread; pass only `VrSettings` (Clone + Send).

3. **Borrow checker in full_render** — simultaneous iteration over zone state (`&self`) and
   calling atlas render (`&mut self`) is rejected. Extract the render call to a free function
   that takes explicit `&mut Atlas` and `&Widget` parameters.

4. **Protocol version bump discipline** — adding a field to `LayoutDescriptor` shifts the
   `widgets` array offset. Always bump `SHM_VERSION`, update `cbindgen.toml` size comment,
   update the JSON schema, and recompile both producer and consumer.

5. **Generated-header drift** — verify the generated C layout against the Rust protocol and
   C++ reader assertions. Protocol v4 requires 64-bit atomic access with sequential consistency;
   replacing it with byte atomics or volatile reads does not preserve the protocol.

6. **`crates/kiki-vr-compositor` has no `kiki-core` dependency** — keep it strictly standalone.
   Duplicate `VrPreviewConfig` / `anchor_from_str` / `theme_preset_from_str` rather than
   introducing a cross-crate dependency.

7. **Zone reset clears widgets** — `update_settings()` resets all zone states. When DCS is
   online this is intentional (real payloads repopulate). When offline, inject mock data
   immediately after the reset to keep the preview visible.

## Related Docs

- [VR Overlay Shared Memory IPC](../ipc/vr-overlay-shmem.md)
- [VR Widget Zone Layout Design](../../crates/kiki-vr/vr-widget-zone-layout.md)
- [Architecture Overview](overview.md)
