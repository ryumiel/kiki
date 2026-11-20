# VR Overlay Shared Memory (kiki-vr-compositor)

## Purpose

Provide a low-latency, lock-free IPC path for VR overlays by publishing the latest **bitmap atlas** + **layout descriptor** to a Windows named shared memory block. The current in-repo consumer is the Windows OpenXR API layer in `openxr-layer/`.

## Contract(s)

Authoritative contract artifacts:
- [contracts/vr-overlay-shmem.schema.json](../../contracts/vr-overlay-shmem.schema.json)

Generated consumer header (for C/C++):
- [crates/kiki-vr-compositor/include/protocol.h](../../crates/kiki-vr-compositor/include/protocol.h)

Schema/header definitions are authoritative. Prose in this document is behavioral guidance.

## Protocol Version 3

This section documents **Protocol Version 3**, which was active from Phase 2 and has since been
superseded by Protocol v4.

The approved successor design is defined in
[../adr/vr-overlay-shared-memory-protocol.md](../adr/vr-overlay-shared-memory-protocol.md)
and reflected in the current schema/header artifacts. Protocol v3 is retained here solely as a
historical reference for the earlier triple-buffer design.

### Key Changes from v2

- **Version bump**: protocol version is `3`.
- **Bidirectional heartbeat**: `ShmHeader` now includes a `consumer_heartbeat` field (u64) written by the C++ OpenXR layer, enabling the producer to detect consumer liveness.
- **Header size**: `ShmHeader` is now 48 bytes (added `consumer_heartbeat` + `_pad` for alignment).
- **Health check**: `VrBridge` tracks consumer heartbeat changes with a 5-second staleness timeout, surfaced via `VrHealthStatus` in the System Health UI.

### Key Changes from v1 (retained in v2+)

- **Layout radius support**: layout includes cylinder radius semantics.
- **Placement semantics**: placement tuple semantics were updated for cylinder layout.
- **Radius sentinel**: `0.0` radius is treated as fallback/default behavior by consumers.

### Atomic Upgrade Policy

The shared memory protocol is strictly versioned and does not support backward compatibility between major versions. **All components** (VrBridge/Producer, Preview, OpenXR layer/Consumer) must be rebuilt against the same `protocol.rs` or `protocol.h` and deployed together. `ShmConsumer::open()` will reject version mismatches and treat the mapping as invalid.

## Protocol Version 4

Protocol v4 is the approved successor defined by
[../adr/vr-overlay-shared-memory-protocol.md](../adr/vr-overlay-shared-memory-protocol.md).
Protocol v4 is now the active lockstep interoperability contract across the Rust
producer/shared-memory implementation, the checked-in generated C header, the desktop preview
path, and the OpenXR consumer. Protocol v3 remains below as historical reference for the earlier
triple-buffer design.

The concrete v4 wire layout is:

- one producer and two fixed consumer roles: `openxr` and `preview`
- a `ShmHeader` with `producer_session_id`, `latest_published_ref`,
  `openxr_reservation_ref`, and `preview_reservation_ref`
- four `FrameSlot` entries, each containing `write_seq_begin`, `write_seq_end`, `frame_ref`,
  `frame_session_id`, one `AtlasSlot`, and one `LayoutDescriptor`
- a packed frame reference token with the canonical encoding
  `frame_ref = (frame_sequence << 8) | slot_index`
- `0` reserved as an invalid frame reference and frame sequences starting at `1` within each
  producer session
- sequentially consistent loads and stores for `producer_session_id`, `latest_published_ref`,
  both reservation fields, and both slot seqlock markers

### Producer publish (v4)

1. Producer selects a reusable slot that is neither the latest published slot nor any slot named
  by a nonzero consumer reservation.
2. Producer writes both slot seqlock markers to the same odd value.
3. Producer copies one coherent atlas+layout payload into that slot.
4. Producer writes the slot `frame_ref` and `frame_session_id`.
5. Producer writes both seqlock markers to the same matching even value.
6. Producer publishes `latest_published_ref` only after the slot has reached the committed even
  sequence.

### Consumer acquire (v4)

1. Consumer loads `producer_session_id` and `latest_published_ref`.
2. Consumer stores that exact frame reference into its per-role reservation field.
3. Consumer reloads `producer_session_id` and `latest_published_ref`; if either changed, it clears
  the reservation and retries.
4. Consumer validates the slot by checking that both seqlock markers match and are even, and that
  the slot `frame_ref` and `frame_session_id` still match the reserved epoch.
5. Consumer clears its reservation back to `0` when it finishes consuming that frame.

The current Rust producer keeps the bridge-facing `write_atlas()` and `write_layout()` calls for
compatibility with existing callers, but only `write_layout()` publishes a consumer-visible frame.
`write_atlas()` stages atlas bytes for the next coherent frame publication.

## Message types (high-level)

Protocol v3 exposes separate shared-memory streams. Protocol v4 replaces them with coherent frame
slots.

### Protocol v3 (historical reference)

- `heartbeat`: monotonically increasing counter written by the producer
- `consumer_heartbeat`: monotonically increasing counter written by the consumer (OpenXR layer), used by the producer for liveness detection
- `layout`: `LayoutDescriptor` published via a triple-buffer
- `atlas`: `AtlasSlot` published via a triple-buffer

### Protocol v4 (current shipped wire layout)

- `producer_session_id`: epoch marker for producer restarts and remaps
- `latest_published_ref`: latest committed frame token
- `openxr_reservation_ref` / `preview_reservation_ref`: per-role slot reservations
- `slots[4]`: coherent atlas+layout frame snapshots guarded by slot-local seqlock markers

## Sequences (examples)

### Producer publish (v3)

1. Producer renders widgets into an atlas.
2. Producer writes `AtlasSlot` into the atlas triple-buffer, then publishes.
3. Producer writes `LayoutDescriptor` into the layout triple-buffer, then publishes.
4. Producer updates `heartbeat`.

In the desktop app, this is implemented by `kiki-vr/src/vr_bridge.rs` using `kiki-vr-compositor::shmem::ShmProducer`. The Core broadcasts `OverlayPayload` events, the desktop app forwards them to `kiki-vr::VrOverlayHandle`, and the VR bridge renders widgets to the atlas and publishes to SHM.

### Consumer acquire (v3)

1. Consumer opens the shared memory mapping by name.
2. Consumer validates `magic` and `version` in `ShmHeader`.
3. Consumer acquires the latest published `AtlasSlot` and `LayoutDescriptor`.
4. Consumer submits the atlas texture + quads using the layout placements.

## SHM Segment Names

| Segment | Name | Producer | Purpose |
|---------|------|----------|---------|
| Live | `Local\KikiVROverlay` | VrBridge | Real-time overlay during DCS session |

Saved-config previewing now uses the preview binary's `--standalone --config <path>`
or `--headless --output <path> --config <path>` modes instead of a second SHM
segment.

The Settings **Show demo in headset** action is distinct from standalone
preview: the existing live producer composes temporary built-in widgets after
ordinary content. It adds no mapping, consumer role or protocol version. Ordinary
placements and settings remain unchanged. Since the descriptor has one cylinder
radius, a draft with a different radius is unavailable. Lease revocation fences
every demo-bearing commit; removal requires a committed frame without that
contribution. A full reservation set delays cleanup rather than confirming it
from queue submission or producer disappearance. See [APP-05](../specs/application-roles-and-lifecycle.md#app-05--temporary-settings-actions).

## Invariants & edge cases

- **SPSC only**: exactly one producer and one consumer are assumed per segment.
- **Fail closed on mismatch**: if magic/version do not match, treat the mapping as invalid.
- **Producer restart**: mapping contents may be reset on producer start; consumers must tolerate sudden resets.
- **Historical heartbeat semantics (v3 only)**: heartbeat was a liveness signal, not a timestamp.
- **Historical consumer heartbeat (v3 only)**: the OpenXR layer wrote `consumer_heartbeat` each
  frame. Protocol v4 has no consumer heartbeat or consumer-liveness diagnosis; see the
  [VR health diagnostics](../arch/vr-system.md#6-health-diagnostics) for current desktop
  observation semantics.
- **Standalone preview isolation**: config-driven standalone or headless previewing does not touch the live SHM segment.

## Protocol v4 invariants (approved / in progress)

- **Coherent publication**: atlas and layout are one frame unit and are never published independently to consumers.
- **Fixed-role readers**: v4 supports exactly two roles, `openxr` and `preview`.
- **Reservation safety**: the producer must not reuse the latest published slot or any slot named by a nonzero reservation field.
- **Epoch safety**: `producer_session_id` and per-slot `frame_session_id` distinguish producer restarts and remaps without destructively clearing reservations.
- **SeqCst correctness**: Rust and C++ must use sequentially consistent loads and stores for every correctness-critical atomic named in [ADR-014](../adr/vr-overlay-shared-memory-protocol.md).
- **Fail-closed torn writes**: if a producer dies after writing an odd seqlock value but before committing the matching even value, consumers must reject that slot snapshot and wait for a later publish in the same epoch or a `producer_session_id` change.
