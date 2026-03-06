# Design: Unified DCS Data Plane (Agent-First)

> **Status:** Implemented
> **Implementation:** `crates/kiki-core/src/context_v2.rs` (ContextSnapshotV2), `crates/kiki-core/src/world_model/mod.rs`
> **Priority:** HIGH
> **Component:** crates/kiki-runtime/src/mod.rs, crates/kiki-api/src/server.rs, crates/kiki-dcs/src/{dcs_bios,vaicom,dcs_lua}, contracts/

## Problem

The Core currently ingests multiple DCS-adjacent sources (DCS-BIOS, VAICOM, and future Lua export) but does not present a single, coherent world model that the Agent Service can rely on.

Symptoms in the current pipeline:

- `GET /v1/state` (HTTP 7201) is primarily DCS-BIOS-derived (`ContextSnapshot`) and does not include comms state (radios/recipients/mission metadata) even though VAICOM is connected.
- VAICOM state is parsed into `VaicomState` but is mostly consumed only inside the VAICOM manager at *execution time* for `COMMS.*` routing.
- There is no explicit separation of:
  - fast-changing telemetry (30 Hz-ish)
  - slower-changing aircraft/system state
  - sporadic events (radio messages, mission enter/exit)
  - connectivity/freshness transitions
- Unit ambiguity (e.g., VAICOM frequencies are in Hz) can leak downstream and cause wrong display or routing decisions.

We need a unified, meaningful data plane primarily to:

1. Build high-quality, current context for agent reasoning.
2. Route and execute intents deterministically (especially `COMMS.*`) using the same canonical data the agent sees.
3. Make debugging and further development tractable (stable contracts + reproducible behavior).

## Current Pipeline (As Implemented)

### Sources and ports

- DCS-BIOS: UDP multicast `239.255.50.10:5010`.
- VAICOM:
  - Commands: UDP `33491`.
  - State chunks: UDP `33492`.
  - Radio message events: UDP `44111`.
- DCS Lua TCP: `44100` (Core connects as client to DCS Lua export server).
- Core-Agent IPC WebSocket: `7200`.
- Core HTTP API: `7201`.

### DCS-BIOS ingestion

- `crates/kiki-dcs/src/dcs_bios/parser.rs` maintains a 64KB memory map updated by frames.
- `crates/kiki-core/src/ingest.rs` converts a curated subset (`F14Telemetry`) into `ContextSnapshot`.
- `crates/kiki-api/src/server.rs` exposes this as the `snapshot` in `GET /v1/state`.

### VAICOM ingestion

- `crates/kiki-dcs/src/vaicom/state.rs` assembles chunked JSON messages into `VaicomState` (typed chunk payloads in `crates/kiki-dcs/src/vaicom/chunks.rs`).
- `crates/kiki-dcs/src/vaicom/events.rs` parses radio message JSON on port `44111` into `MessagePayload`.
- `crates/kiki-runtime/src/vaicom_task.rs` uses VAICOM state at execution time in `run_vaicom_manager()` to construct:
  - `VaicomRadioState` from chunk 2 (`crates/kiki-dcs/src/vaicom/radio.rs`)
  - `RecipientRegistry` from chunks 4-8 (`crates/kiki-dcs/src/vaicom/recipients.rs`)

### External surfaces today

- HTTP 7201:
  - `GET /v1/state` (poll): revision, basic service flags, DCS-BIOS-derived snapshot.
  - `POST /v1/command`: executes `ToolRequest`.
- WS 7200 (push + RPC): tool_request/response, overlay, transcript, agent_status (see `docs/ipc/core-agent.md`).

## Proposal

### Summary

Introduce a single Core-owned world model and expose it via:

1. `GET /v1/state`: slow snapshot for debugging and as a resync baseline.
2. `GET /v1/stream` (SSE): server->client stream of typed frames with explicit lanes:
   - `telemetry`: fast lane (small, stable fields)
   - `state`: slow lane (on-change or low-rate; includes DCS-BIOS subscription deltas)
   - `event`: sporadic, loss-intolerant events (radio messages, mission enter/exit, etc.)
   - `status`: connectivity/freshness transitions, resync requests, source epoch changes

Agent Service subscribes to SSE, maintains a local cache, and uses the Core-produced structured facts to build LLM prompts and route intents. Commands remain on the existing WS 7200 IPC or `POST /v1/command`.

### Key design principles

- **Core owns semantics**: unit normalization, freshness/staleness, recipient identity/dedupe, and source reconciliation.
- **Contract-first**: message shapes are JSON schemas under `contracts/`.
- **Bounded and lane'd**: fast telemetry stays small; large/high-cardinality state is delivered via subscriptions and deltas.
- **Reconnect-safe**: every frame is ordered; clients can replay from `Last-Event-ID` or receive `resync_required`.

## Unified World Model

Define an internal store (names are illustrative):

- `WorldModel`
  - `sources`: per-source connectivity, `observed_at`, `stale`, and `epoch`.
  - `telemetry`: curated fast lane fields.
  - `aircraft_state`: slower-changing state and derived values.
  - `comms`: VAICOM-derived mission/player/radios/recipients.
  - `events`: transient stream events and optional short ring buffer.

### Freshness and epochs

Each source maintains:

- `connected`: boolean
- `last_seen_at`: monotonic timestamp (internal) and/or ISO timestamp (external)
- `stale`: boolean derived from `now - last_seen_at > threshold`
- `epoch`: integer that increments when the source restarts or a "world reset" occurs (e.g., VAICOM reconnect)

## DCS-BIOS: Catalog + Subscriptions + Change Sets

### Why

"Get all DCS-BIOS data for F-14" is too large to ship as one mega snapshot at 30 Hz. A scalable approach is:

- maintain raw memory map
- generate a catalog of controls/indicators
- let clients subscribe to control IDs
- publish change sets + periodic resync snapshots

### Catalog generation

Source of truth:

- `third_party/dcs-bios/Scripts/DCS-BIOS/lib/modules/aircraft_modules/F-14.lua`

Build-time script approach: parse F-14.lua → JSON artifact checked into contracts/. No runtime Lua dependency. Expose it via HTTP (or embed in the binary), including:

- control id
- read spec (address/mask/shift, string length)
- data type and units
- human metadata (category/description)

### Subscriptions

Clients subscribe to sets of control IDs.

Minimum safety limits:

- max subscribed IDs per client
- max update rate per client
- max bytes per frame
- bounded replay buffer; lagging clients receive `resync_required`

## VAICOM: Comms Model

VAICOM provides (already parsed in-tree):

- mission context (chunks 1 and 3)
- player + radios (chunk 2)
- recipients registry (chunks 4-8)
- radio message events (port 44111)

Additionally, VAICOM supports mission lifecycle beacons as plain text:

- mission start: `missiondata.update.beacon.lock`
- mission end: `missiondata.update.beacon.unlock`

Core should parse these as `event` frames and also update `status`/`comms` state.

Frequency units:

- VAICOM provides radio/recipient frequencies in Hz.
- Core should normalize and expose a single canonical MHz representation (f64) to prevent downstream ambiguity.

## External Interfaces

### HTTP snapshot (existing; evolve)

- `GET /v1/state`
  - remains low-rate/poll-friendly
  - returns full `ContextSnapshotV2` sections at the top level
  - top-level sections: `engine`, `fuel`, `controls`, `systems`, `warnings`, `armament`, `identity`, `power_state`
  - `snapshot` object is minimal: `kinematics`, `phase`, `phase_confidence`
  - adds per-source freshness and comms summary
  - optionally includes full comms state and/or subscription state when explicitly requested

Schema: `contracts/unified-state.schema.json`

### SSE stream (new)

- `GET /v1/stream`
  - content-type `text/event-stream`
  - ordered frames with monotonic `seq`
  - supports `Last-Event-ID` replay within a bounded ring buffer

Frame schema: `contracts/stream-frame.schema.json`

## Correctness, Ordering, and Reconnect

### Ordering

Each frame includes:

- `schemaVersion`
- `seq` (monotonic)
- `snapshotSeq` (the baseline snapshot sequence for deltas)
- per-source `epoch`

### Resync rules

If the server cannot replay a client-provided `Last-Event-ID` (buffer too small), it sends:

- `status` frame: `{ kind: "resync_required" }`

The client then fetches `GET /v1/state` as a baseline and resumes streaming.

### Delta integrity

For subscription-driven state, Core may include a deterministic checksum in snapshot and in deltas.

Client can validate:

- apply deltas from `snapshotSeq`
- derived checksum matches Core checksum

## Security and resource controls

- Default bind remains localhost (consistent with `CORE_BIND_ADDR` default behavior).
- Enforce connection and subscription limits:
  - MAX_SSE_CLIENTS=8
  - MAX_RING_BUFFER_EVENTS=1024
  - TELEMETRY_COALESCE_MS=250
  - MAX_SUBSCRIBED_IDS=256
  - MAX_DELTA_BYTES=16384
- Avoid streaming sensitive mission data to non-local interfaces without opt-in authentication.

## Migration Plan

Phase 1: Contracts + minimal unified state

- Add schemas for unified snapshot + stream frames + DCS-BIOS catalog/delta.
- Expand `GET /v1/state` to include per-source freshness and comms summary.
- Normalize VAICOM frequency units internally.
- Parse VAICOM beacons and expose as events/status.

Phase 2: SSE stream

- Add `GET /v1/stream` with `telemetry`, `status`, and `event` lanes.
- Add `state` lane for comms updates (radios/recipients) at low rate or on-change.

Phase 3: DCS-BIOS catalog + subscriptions

- Generate catalog from F-14.lua and expose it.
- Implement subscription-based deltas + periodic subscription snapshots.

Phase 4: Lua export mission data (Deferred — not in current scope)

- Extend DCS Lua TCP (Core connects as client) to emit mission lifecycle and other structured events, unify into the same stream.

## Testing Plan

- Unit tests:
  - VAICOM beacon parsing (lock/unlock)
  - frequency normalization
  - recipient dedupe
  - delta apply + checksum

- Integration tests:
  - SSE stream ordering + reconnect (Last-Event-ID)
  - resync_required behavior

## Success Criteria

- Agent Service can build context without polling and without re-deriving VAICOM/DCS-BIOS semantics.
- `COMMS.*` routing uses the same canonical recipient/radio model the agent sees.
- Clients can reconnect and resync deterministically.
- No unbounded buffering; lagging clients resync.
