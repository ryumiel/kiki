# Design: DCS-BIOS Catalog + Subscriptions + Change Sets

> **Status:** Implemented
> **Implementation:** `crates/kiki-api/src/subscriptions.rs`, `crates/kiki-api/src/stream.rs`, `crates/kiki-dcs/src/dcs_bios/`, `crates/kiki-tools/src/bin/generate_catalog/`
> **Priority:** HIGH
> **Component:** crates/kiki-dcs/src/dcs_bios, crates/kiki-api/src/subscriptions.rs, crates/kiki-api/src/stream.rs, crates/kiki-tools/src/bin/generate_catalog, contracts/

## Problem

DCS-BIOS exposes a large set of cockpit state for the F-14 (hundreds of controls/indicators). Shipping "all data" every tick is not feasible for agent consumption.

We need:

- a stable, versioned description of available values (catalog)
- a subscription mechanism for consumers to request only what they need
- change sets (deltas) with reconnect safety and bounded buffering

## Source of Truth

- **Authoritative Definition**: DCS-BIOS native JSON files shipped with the DCS-BIOS module (e.g., `F-14.json`, `CommonData.json`). These are the ground truth for addresses, masks, and shifts as seen by the game.
- **Protocol**: Binary frames updating a 64KB memory map (implemented in `crates/kiki-dcs/src/dcs_bios/parser.rs`).
- **Loader**: `kiki_dcs::dcs_bios::json_loader::load_aircraft_controls()` resolves an aircraft variant via `AircraftAliases.json`, then loads all module JSONs into a flat `HashMap<String, ControlDef>`.
- **Telemetry Extraction**: `IngestCoordinator` uses loaded definitions for the telemetry pipeline. `DcsControlCatalog` owns subscription-value decoding over the same loaded map, behind the Core catalog boundary.

## Control Definitions

Controls are loaded at runtime from DCS-BIOS native JSON files — no hand-maintained catalog or code generation step is required.

Each `ControlDef` contains:

- `identifier`: stable control identifier (e.g., `PLT_GEAR_LEVER`)
- `category`, `description`: metadata
- `outputs`: a list of `OutputDef` variants:
  - `OutputDef::Integer { address, mask, shift_by, max_value }` — numeric outputs
  - `OutputDef::Str { address, max_length }` — string outputs

## Subscriptions

`kiki-runtime` supplies its loaded `DcsControlCatalog` to the stream broadcaster.
`kiki-api` validates IDs and manages deltas through the Core domain boundary; it
does not import DCS-BIOS definition types in production. The adapter reads only
the first declared output and preserves the established integer, boolean, and
string behavior. See [Control Catalog Boundary](../adr/control-catalog-boundary.md).

### Subscription model

Consumers subscribe by IDs (and optionally by category):

- `subscribe`: set of IDs
- `unsubscribe`: set of IDs

Current implementation supports both registration-time and explicit updates:

- `GET /v1/stream?client_id=...&subscribe=...` registers an SSE client and optional initial control IDs
- `POST /v1/subscriptions?client_id=...` applies incremental subscribe or unsubscribe updates without reconnecting

### Limits

- max IDs per client: 256
- max bytes/frame: 16384
- max updates/sec per client: 10
- max clients: 8

If a client exceeds limits, server responds with `status` events and may drop the connection.

## Change Sets (Deltas)

### Schema

`contracts/dcs-bios-delta.schema.json` defines patch operations:

- `{ op: "upsert", id, value }`
- `{ op: "remove", id }`

### Ordering and resync

Each delta frame includes:

- `seq` (monotonic)
- `snapshot_seq` (baseline)
- `epoch` (source reset counter)
- `observed_at` (ISO-8601 timestamp for the whole batch; top-level frame field, not per-op)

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
