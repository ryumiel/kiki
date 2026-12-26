# kiki-vr

## Purpose

`kiki-vr` runs the Windows VR overlay worker for desktop and headless hosts.
Its Send+Sync `VrOverlayHandle` keeps the compositor's !Send COM/DirectWrite
dependencies on a dedicated thread.

This crate was extracted from `crates/kiki-desktop/src/` to isolate VR-specific code into a standalone workspace member.

## Public API

### Exported types

- `VrOverlayHandle` (Windows) — Send+Sync handle for the VR overlay thread. Queues `VrCommand` messages and manages the worker lifecycle.
- `VrOverlay` (Windows) — High-level overlay wrapper delegating to `VrBridge`.
- `VrSettings` — Configuration for VR zone layout, themes, and widget behavior. Cross-platform (used by settings UI).
- `ZoneConfig` — Per-zone configuration (anchor, enabled, max widgets).
- `StyleOverridesConfig` — User style overrides (colors, fonts, opacity).

### Threading model

`VrOverlayHandle` spawns a dedicated OS thread:

```
Integration VR forwarder
     │
     ▼ VrOverlayHandle::send(VrCommand::Payload(payload)) — bounded sync_channel(64)
VR Thread
     │
     ├─ recv_timeout(50ms) — blocks without busy-waiting
     ├─ Drain remaining messages (preserves throughput)
     ├─ VrOverlay::update(payload) → VrBridge renders to atlas + SHM
     └─ VrOverlay::tick() every 250ms (auto-dismiss, re-render)
```

**Backpressure**: If the channel is full (64 messages), `send()` returns `TrySendError::Full` and the forwarder drops the payload.

**Shutdown**: `request_stop()` closes the command channel. `join()` waits for
the worker to exit and reports a worker panic. Both gated and legacy workers
discard queued work after retirement. If the worker published content, it
retries until an empty frame commits. This removes any headset demo and
clears the HUD for consumers that keep the mapping open after the worker
exits. `Drop` disconnects before joining as a fallback.

**Health**: The handle records completed worker observations with a five-second monotonic expiry.
Payload receipt and coherent publication are historical observations; they do not prove a consumer
is alive. See [VR health diagnostics](../../docs/arch/vr-system.md#6-health-diagnostics).

## Dependencies

- `kiki-core` — For `OverlayPayload` contract type
- `kiki-vr-compositor` (Windows only) — For `VrBridge`, atlas rendering, `ShmProducer`

## Build & Test

```powershell
# Build (cross-platform — VR code is cfg(windows)-gated)
cargo build -p kiki-vr

# Tests
cargo test -p kiki-vr
```

## Integration

Integration's [VR forwarder](../kiki-runtime/src/wiring.rs) delivers visual
`OverlayPayload` messages to the worker. `VrBridge` manages widget placement
and expiry and uses the compositor to publish frames for the OpenXR layer.
Integration handles earcons independently, even when VR is disabled.
See [overlay channel ownership](../../docs/arch/vr-system.md#8-overlay-channel-ownership).

## Related

- [architecture.md](architecture.md) — local thread boundary, DND flow, and SHM publication path
- [kiki-vr-compositor](../kiki-vr-compositor/README.md) — Standalone atlas rendering and SHM library
- [VR Overlay SHM IPC](../../docs/ipc/vr-overlay-shmem.md) — Shared memory protocol
- [VR Widget Zone Layout](vr-widget-zone-layout.md) — Zone configuration design
- [OpenXR Layer](../../openxr-layer/README.md) — SHM consumer (C++ OpenXR API layer)
