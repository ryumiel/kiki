# kiki-vr

## Purpose

`kiki-vr` is the VR runtime wrapper for Kiki. It provides a Send+Sync `VrOverlayHandle` that manages VR overlay rendering on a dedicated thread, bridging the async Tauri desktop app with the !Send COM/DirectWrite dependencies in `kiki-vr-compositor`.

This crate was extracted from `crates/kiki-desktop/src/` to isolate VR-specific code into a standalone workspace member.

## Public API

### Exported types

- `VrOverlayHandle` (Windows) — Send+Sync handle for the VR overlay thread. Receives `OverlayPayload` via bounded channel and manages lifecycle.
- `VrOverlay` (Windows) — High-level overlay wrapper delegating to `VrBridge`.
- `VrSettings` — Configuration for VR zone layout, themes, and widget behavior. Cross-platform (used by settings UI).
- `ZoneConfig` — Per-zone configuration (anchor, enabled, max widgets).
- `StyleOverridesConfig` — User style overrides (colors, fonts, opacity).

### Threading model

`VrOverlayHandle` spawns a dedicated OS thread:

```
Caller thread (async Tauri)
     │
     ▼ VrOverlayHandle::send(payload) — try_send on bounded sync_channel(64)
VR Thread
     │
     ├─ recv_timeout(50ms) — blocks without busy-waiting
     ├─ Drain remaining messages (preserves throughput)
     ├─ VrOverlay::update(payload) → VrBridge renders to atlas + SHM
     └─ VrOverlay::tick() every 250ms (auto-dismiss, re-render)
```

**Backpressure**: If the channel is full (64 messages), `send()` returns `TrySendError::Full` and the payload is dropped. At 250ms tick rate, this represents ~16 seconds of stall before any data loss.

**Shutdown**: `request_stop()` closes the command channel. `join()` waits for
the worker to exit and reports a worker panic. Both gated and legacy workers
discard queued work after retirement. A published headset demo retains its
removal obligation until an ordinary-only frame commits, retrying failed writes
before the worker exits. `Drop` disconnects before joining as a fallback.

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

The desktop launcher depends on `kiki-vr` and wires it into the overlay event flow:

1. Core creates `broadcast::channel<OverlayPayload>(64)` in `CoreRuntime`
2. Launcher subscribes to the broadcast and creates `VrOverlayHandle::new(&vr_settings)`
3. On each received payload, launcher calls `vr_handle.send(payload)`
4. VR thread processes payloads → VrBridge renders → ShmProducer publishes
5. OpenXR API layer (`openxr-layer/`) reads SHM and submits quad layers

See [Architecture Overview](../../docs/arch/overview.md) for the system-level VR overlay pipeline diagram.

## Related

- [architecture.md](architecture.md) — local thread boundary, DND flow, and SHM publication path
- [kiki-vr-compositor](../kiki-vr-compositor/README.md) — Standalone atlas rendering and SHM library
- [VR Overlay SHM IPC](../../docs/ipc/vr-overlay-shmem.md) — Shared memory protocol
- [VR Widget Zone Layout](vr-widget-zone-layout.md) — Zone configuration design
- [OpenXR Layer](../../openxr-layer/README.md) — SHM consumer (C++ OpenXR API layer)
