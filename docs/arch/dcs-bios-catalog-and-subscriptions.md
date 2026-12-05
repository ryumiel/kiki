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

## Receiver and byte receipts

Core marks the local DCS-BIOS path ready after binding the UDP socket and joining the multicast group. Closing the receiver opens an interruption. The next ready receiver starts a new session awaiting its first complete record. Silence can make reconstructed readings stale while the receiver retains its history of completed address ranges. Remote shutdown and the number of lost datagrams remain unknown.

Only an in-bounds, nonempty memory record completed in the current stream advances the Core receipt time. The address ranges describe bytes received in complete records for the current receiver and mission, with inclusive endpoints. A delta that updates B leaves A observed while its provenance remains valid. A partial overwrite can make a current reading unavailable until the record completes. After invalidation, receiving B alone establishes evidence only for B. Archived receiver sessions retain their final observed ranges. Raw BIOS records carry no producer game time.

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

## Qualified metadata projection

The read-only context catalog is separate from the first-output subscription
API. Core owns immutable metadata/page types in
`crates/kiki-core/src/cockpit_metadata.rs`; `ControlCatalog` optionally supplies
that projection. The DCS adapter composes it from the complete loaded output
vectors and the aircraft-owned
[reviewed mapping](../../contracts/aircraft/f-14/cockpit-metadata.json).
Runtime supplies the F-14B projection to the same broadcaster that owns the
subscription catalog; HTTP transport consumes only Core types. Simulation and
unconfigured catalogs can omit metadata without changing legacy subscriptions.

The reviewed map assigns exact identifier/output keys to electrical, hydraulic,
engines/fuel and radar groups, with explicit seat assignments. It deliberately
does not promote native categories or identifier-prefix guesses into reviewed
membership. Initial entries cover generator selections and warning indications,
hydraulic pressures and selectors, engine/fuel indications, and RIO radar
selectors/settings. Missing membership means unreviewed coverage, not absence
of the control or system. Input definitions remain non-executable metadata.

For those keys, reconstruction supplies potential units, interpretation and
reviewed selector labels only when the loaded address/type/mask/shift/domain
matches the corresponding profile output. All other output identities remain
present and uninterpreted. This projection does not bypass live reconstruction
qualification, infer physical quantities from raw fractions, or establish
operational health from a selected control. The metadata revision covers both
loaded definitions and reviewed semantics. Catalog instances retain bounded
pages and opaque cursor identities; replacement expires their continuations.

The [Core–Rio protocol](../ipc/core-rio.md#qualified-read-only-cockpit-catalog)
owns endpoint behavior; the [catalog schema](../../contracts/cockpit-catalog.schema.json)
owns wire shape. Adapter tests compare curated coverage and semantics against
the bundled catalog and reconstruction evidence, including added, input-only
and drifted outputs. Core tests check row/UTF-8 limits and cursor replacement;
API tests exercise the production router with authentication and a runtime that
rejects any command-dispatch attempt.
