# Design: DCS-BIOS Catalog + Subscriptions + Change Sets

> **Status:** Accepted
> **Priority:** HIGH
> **Component:** src/adapters/dcs_bios, src/api/server.rs, contracts/

## Problem

DCS-BIOS exposes a large set of cockpit state for the F-14 (hundreds of controls/indicators). Shipping "all data" every tick is not feasible for agent consumption.

We need:

- a stable, versioned description of available values (catalog)
- a subscription mechanism for consumers to request only what they need
- change sets (deltas) with reconnect safety and bounded buffering

## Source of Truth

- DCS-BIOS export protocol: binary frames updating a 64KB memory map (already implemented in `src/adapters/dcs_bios/parser.rs`).
- Control definitions: `third_party/dcs-bios/Scripts/DCS-BIOS/lib/modules/aircraft_modules/F-14.lua`.

`test-data/dcs-bios/dcsbios_data.json` is a capture of raw export bytes and is not the control definition schema.

## Catalog

### Artifact generation

Generate a catalog artifact (JSON) with a stable schema (`contracts/dcs-bios-catalog.schema.json`).

Build-time script approach:
- Parse `F-14.lua` using a helper tool.
- Extract all `define...` calls.
- Emit a single compressed JSON artifact.
- Artifact is checked into the repository under `contracts/` or `assets/`.
- No runtime Lua parsing is performed by the Core.

Required fields per control:

- `id`: stable control identifier (e.g., `PLT_GEAR_LEVER`)
- `dataType`: `bool|u16|i16|f32|string|enum|bitfield`
- read spec:
  - numeric: `address`, `mask`, `shift`, `maxValue`
  - string: `address`, `length`
- metadata: `category`, `description`, `units`

### Versioning

Catalog must include:

- `version` (schema/version)
- `aircraft` (e.g., `F-14B`)
- `generatedAt`
- `source` info (path, optional hash)

Any catalog change increments a `catalogVersion`.

## Subscriptions

### Subscription model

Consumers subscribe by IDs (and optionally by category):

- `subscribe`: set of IDs
- `unsubscribe`: set of IDs

Initial implementation can be query-based (SSE URL params) and later evolve to an explicit subscribe endpoint.

### Limits

- max IDs per client: 256
- max bytes/frame: 16384
- max updates/sec per client: 10
- max clients: 8

If a client exceeds limits, server responds with `status` events and may drop the connection.

## Change Sets (Deltas)

### Schema

`contracts/dcs-bios-delta.schema.json` defines patch operations:

- `{ op: "upsert", id, value, observedAt }`
- `{ op: "remove", id }`

### Ordering and resync

Each delta frame includes:

- `seq` (monotonic)
- `snapshotSeq` (baseline)
- `epoch` (source reset counter)

Reconnect:

- client supplies `Last-Event-ID`
- server replays within bounded buffer
- if replay not possible: emit `status: resync_required` and require a snapshot fetch

### Deterministic checksum (Deferred)

Optional but recommended:

- snapshot includes `checksum` over current subscribed values
- deltas include `checksumAfter`

Client can validate the stream hasn't drifted.

## Data cadence

- Memory map updates at DCS-BIOS rate (~30 Hz).
- Subscription deltas should be rate-limited (e.g., coalesce changes over 50-100ms windows) to prevent flooding.

## Success Criteria

- Catalog can be fetched and validated.
- Subscribed deltas update reliably with bounded memory.
- Client reconnect can replay or cleanly resync.
