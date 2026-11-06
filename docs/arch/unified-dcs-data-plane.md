# Unified DCS Data Plane

> **Status:** Living document reflecting current implementation state.
> **Last Updated:** March 8, 2026 (AFDS architecture promotion pass)

This document defines the stable runtime-side data plane that reconciles DCS-BIOS, VAICOM, and the optional DCS Lua export into one world model and exposes that state to local runtime consumers and Rio. [ADR-008](../adr/dcs-source-selection.md) owns the durable source-selection policy; this document owns the system shape, invariants, and publication surfaces that implement that policy.

## Boundary

- Core owns source reconciliation, unit normalization, freshness/staleness, recipient identity, and derived gating fields.
- Rio consumes Core-produced state through contracts and does not recreate DCS-specific semantics. See [rio-boundary.md](rio-boundary.md).
- `docs/arch/` owns the current cross-module data-plane architecture. External-system integration notes are indexed from [../knowledge/README.md](../knowledge/README.md).

## Sources and Responsibilities

| Source | Transport | Canonical responsibility |
|--------|-----------|--------------------------|
| DCS-BIOS | UDP multicast `239.255.50.10:5010` | Cockpit telemetry, panel discretes, warnings, and other indicated system state |
| VAICOM state | UDP `33492` | Comms world model, player/radio state, mission context, recipient registry |
| VAICOM events | UDP `44111` | Radio-message and mission-lifecycle events |
| DCS Lua export | TCP `44100` (Core as client) | Actual physics values, inventory, and extended telemetry not available from DCS-BIOS |

The three-source model is semantic rather than source-loyal. DCS-BIOS remains the default source for indicated cockpit state, VAICOM remains authoritative for the comms world model, and DCS Lua contributes high-fidelity physics and inventory where available.

## World Model Ownership

### Observed context publication

`WorldModel.context` contains the Core occurrence reducer and its private
session mapping. `runtime/context_task.rs` applies admitted producer observations,
clears invalidated current projections and publishes their new context snapshot
under the same WorldModel write boundary. Snapshot queries read that revision
atomically. Stream publication retires old pending telemetry/deltas before the
new Binding becomes visible. The [IPC owner](../ipc/core-rio.md#observed-mission-context)
defines wire identity and comparison semantics.

DCS-BIOS retains its indication/source qualification. The UDP task captures the
observed Core Binding before reconstruction, invalidates parser receipts when it
changes, and rejects a completed sample if that Binding changed before model
publication. Cached or partial pre-fence reconstruction cannot restore readings.
This is Core-local sample association, not an invented Export registration or proof
of the original creation time of opaque/native-buffered UDP work. Newly collected
readings still require the existing source/profile/receipt checks; missing evidence
remains unavailable. Unassociated legacy Lua/panel callbacks cannot override the
bridge-qualified view.

Action admission and final UDP/Lua first-write decisions share the full Binding
dispatch fence. WorldModel critical sections do not perform transport I/O;
transport readiness waits occur outside the short nonblocking send decision.
Already-started effects retain their outcome and are never replayed on recovery.

The data plane converges in `kiki-api::WorldModel`, with `ContextSnapshotV2` as the externally published snapshot shape. The model separates concerns into four broad categories:

- `telemetry`: small fast-changing flight fields used for gating and high-rate updates
- `state`: slower-changing aircraft, systems, and comms sections
- `event`: transient mission or radio events that should be streamed rather than polled
- `sources`: per-source connectivity, freshness, and epoch metadata

Freshness is explicit. Each source tracks whether it is connected, when it was last observed, whether it is stale, and a source epoch that changes on source restarts or world resets. The deprecated v1 `ContextSnapshot` remains only for limited internal heuristics; published state is defined by `ContextSnapshotV2` and the contracts under [../../contracts/](../../contracts/).

## External Surfaces

### Snapshot Surface

`GET /v1/state` on port `7201` is the low-rate snapshot and resync baseline.

- Contract: [../../contracts/unified-state.schema.json](../../contracts/unified-state.schema.json)
- Includes authoritative top-level snapshot sections plus source freshness and comms summary
- Exists for debugging, polling clients, and stream resynchronization

### Streaming Surface

`GET /v1/stream` on port `7201` emits ordered SSE frames for incremental updates.

- Contract: [../../contracts/stream-frame.schema.json](../../contracts/stream-frame.schema.json)
- Frame lanes: `telemetry`, `state`, `event`, `status`
- Used by Rio to maintain an authoritative local cache without re-deriving DCS semantics

### Subscription Surface

The stream registration path and the explicit update path are both implemented.

- `GET /v1/stream` accepts optional `client_id` and `subscribe` query parameters during first registration
- `POST /v1/subscriptions` applies incremental subscribe or unsubscribe updates for a connected SSE client without reconnecting

### Command Surface Relationship

State publication is separate from command execution.

- WebSocket `7200` remains the command and response channel described in [../ipc/core-rio.md](../ipc/core-rio.md)
- `POST /v1/command` remains the HTTP execution surface
- The data plane defines state and event publication, not an alternate command protocol

## Ordering and Recovery Invariants

The state stream is reconnect-safe and bounded.

- Frames carry a monotonic `seq`, a `snapshot_seq` baseline, and per-source epoch information
- Clients may resume with `Last-Event-ID` when the bounded replay window still covers the requested sequence
- If replay is no longer possible, Core emits `resync_required` and the client must reload `GET /v1/state`
- Lagging consumers resync instead of forcing the runtime to hold unbounded buffers

## Stable Ownership Rules

- Core is the only layer allowed to normalize frequency units, deduplicate recipients, and reconcile overlapping sources
- Source-specific adapters may project raw data into the world model, but they do not redefine external contracts on their own
- Rio-facing reasoning uses Core-produced state rather than duplicating DCS-BIOS or VAICOM parsing in TypeScript

## Related Docs

- [overview.md](overview.md) — system topology and runtime shape
- [rio-boundary.md](rio-boundary.md) — Core vs Rio contract rules
- [../adr/dcs-source-selection.md](../adr/dcs-source-selection.md) — durable source-selection rationale
- [../knowledge/README.md](../knowledge/README.md) — external-system integration notes
- [dcs-data-source-implementation.md](dcs-data-source-implementation.md) — implementation-specific merge and rollout notes
- [dcs-bios-catalog-and-subscriptions.md](dcs-bios-catalog-and-subscriptions.md) — catalog and subscription design details
