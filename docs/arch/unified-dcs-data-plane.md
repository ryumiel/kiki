# Unified DCS Data Plane

> **Status:** Living document reflecting current implementation state.
> **Last Updated:** March 7, 2026 (AFDS architecture promotion pass)

This document defines the stable Core-owned data plane that reconciles DCS-BIOS, VAICOM, and the optional DCS Lua export into one world model and exposes that state to local runtime consumers and the Agent Service. [ADR-008](../adr/adr-008-dcs-source-selection.md) owns the durable source-selection policy; this document owns the system shape, invariants, and publication surfaces that implement that policy.

## Boundary

- Core owns source reconciliation, unit normalization, freshness/staleness, recipient identity, and derived gating fields.
- Agent Service consumes Core-produced state through contracts and does not recreate DCS-specific semantics. See [agent-service-boundary.md](agent-service-boundary.md).
- `docs/arch/` owns the current cross-module data-plane architecture. External-system integration notes and a few legacy analyses are indexed from [../knowledge/README.md](../knowledge/README.md), even though some older deep dives for this area still remain under `docs/arch/` until a later bounded cleanup.

## Sources and Responsibilities

| Source | Transport | Canonical responsibility |
|--------|-----------|--------------------------|
| DCS-BIOS | UDP multicast `239.255.50.10:5010` | Cockpit telemetry, panel discretes, warnings, and other indicated system state |
| VAICOM state | UDP `33492` | Comms world model, player/radio state, mission context, recipient registry |
| VAICOM events | UDP `44111` | Radio-message and mission-lifecycle events |
| DCS Lua export | TCP `44100` (Core as client) | Actual physics values, inventory, and extended telemetry not available from DCS-BIOS |

The three-source model is semantic rather than source-loyal. DCS-BIOS remains the default source for indicated cockpit state, VAICOM remains authoritative for the comms world model, and DCS Lua contributes high-fidelity physics and inventory where available.

## Core-Owned World Model

The data plane converges in the Core-owned `WorldModel`, with `ContextSnapshotV2` as the externally published snapshot shape. The model separates concerns into four broad categories:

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
- Used by the Agent Service to maintain an authoritative local cache without re-deriving DCS semantics

### Command Surface Relationship

State publication is separate from command execution.

- WebSocket `7200` remains the command and response channel described in [../ipc/core-agent.md](../ipc/core-agent.md)
- `POST /v1/command` remains the HTTP execution surface
- The data plane defines state and event publication, not an alternate command protocol

## Ordering and Recovery Invariants

The state stream is reconnect-safe and bounded.

- Frames carry a monotonic `seq`, a `snapshotSeq` baseline, and per-source epoch information
- Clients may resume with `Last-Event-ID` when the bounded replay window still covers the requested sequence
- If replay is no longer possible, Core emits `resync_required` and the client must reload `GET /v1/state`
- Lagging consumers resync instead of forcing the runtime to hold unbounded buffers

## Stable Ownership Rules

- Core is the only layer allowed to normalize frequency units, deduplicate recipients, and reconcile overlapping sources
- Source-specific adapters may project raw data into the world model, but they do not redefine external contracts on their own
- Agent-facing reasoning uses Core-produced state rather than duplicating DCS-BIOS or VAICOM parsing in TypeScript

## Related Docs

- [overview.md](overview.md) — system topology and runtime shape
- [agent-service-boundary.md](agent-service-boundary.md) — Core vs Agent contract rules
- [../adr/adr-008-dcs-source-selection.md](../adr/adr-008-dcs-source-selection.md) — durable source-selection rationale
- [../knowledge/README.md](../knowledge/README.md) — external-system integration notes and remaining legacy residents pending reclassification
- [../knowledge/dcs-data-source-investigation-appendix.md](../knowledge/dcs-data-source-investigation-appendix.md) — supporting source analysis behind ADR-008
- [../knowledge/dcs-data-source-implementation.md](../knowledge/dcs-data-source-implementation.md) — implementation-specific merge and rollout notes
- [dcs-bios-catalog-and-subscriptions.md](dcs-bios-catalog-and-subscriptions.md) — catalog and subscription design details
