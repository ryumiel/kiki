# kiki-vr Architecture

## Data Flow

```text
Core overlay broadcast / desktop subscriber
  ↓
VrOverlayHandle::send(VrCommand)
  ↓  bounded sync_channel(64)
Dedicated VR thread
  ├─ recv_timeout(50ms)
  ├─ drain pending commands
  ├─ poll flight-phase watch receiver
  ├─ VrOverlay::update()/update_phase()/update_settings()
  └─ tick every 250 ms
        ↓
VrOverlay
  ├─ do-not-disturb queue by flight phase
  └─ forwards active payloads to VrBridge
        ↓
VrBridge
  ├─ map OverlayPayload → widget renderers
  ├─ maintain per-zone FIFO widget stacks
  ├─ animate fade-in / dismiss
  └─ render atlas + publish layout / pixels
        ↓
kiki-vr-compositor shared-memory publisher
  ↓
Preview app / OpenXR layer consumers
```

## Key Design Decisions

### 1. Dedicated-thread isolation for `!Send` overlay state

`VrOverlay`, DirectWrite-backed atlas state, and the Windows shared-memory producer stay on one OS thread. The `Send + Sync` `VrOverlayHandle` owns that worker's lifetime; its cloneable `HeadsetDemoEndpoint` submits demo commands to the same pinned worker without owning its handle or resolving a successor.

### 2. Bounded command delivery in queue order

- `VrOverlayHandle::send()` uses a bounded `sync_channel(64)` so the desktop event loop never blocks on VR rendering.
- `UpdateSettings` commands are applied in queue order without coalescing, preserving their ordering relative to headset-demo lifecycle commands.

### 3. Phase-aware suppression in `VrOverlay`

`VrOverlay` owns the do-not-disturb queue. Non-warning payloads are buffered during configured DND phases and replayed when the phase exits, while warning/error subtitles bypass the queue.

### 4. Zone-local widget ownership in `VrBridge`

Each overlay zone owns a FIFO stack, auto-dismiss timer, and animation state. The bridge re-renders the whole atlas after each mutation so the published layout and atlas pixels always describe the same widget set.

## Non-Obvious Constraints

- Windows-only overlay internals depend on `kiki-vr-compositor`; cross-platform builds still expose `VrSettings` and profile management without instantiating the bridge.
- `VrOverlayHandle` disconnects the command sender before joining the worker. The Runtime adapter owns the join result through application retirement.
- `tick()` drives both widget expiry and health updates; passive cleanup does not happen unless the dedicated thread loop is running.
- Channel overflow drops work and logs warnings by design; the desktop caller should treat the send result as advisory rather than as a blocking reliability guarantee.

## Failure Modes

- Bridge construction failure disables live overlay rendering but leaves settings/profile state available to the caller.
- Lagged or disconnected command delivery is reported through warnings and degraded health instead of stalling the desktop runtime.
