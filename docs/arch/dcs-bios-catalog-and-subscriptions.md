# DCS-BIOS cockpit catalog

The [unified data plane](unified-dcs-data-plane.md) publishes telemetry from
the World Model. The catalog describes available controls and their outputs.
See [Core–Rio SSE](../ipc/core-rio.md#sse-state-streaming) for stream delivery
and migration guidance for callers that previously requested control IDs.

## Source of Truth

- **Authoritative Definition**: DCS-BIOS native JSON files shipped with the DCS-BIOS module (e.g., `F-14.json`, `CommonData.json`). These are the ground truth for addresses, masks, and shifts as seen by the game.
- **Protocol**: Binary frames updating a 64KB memory map (implemented in `crates/kiki-dcs/src/dcs_bios/parser.rs`).
- **Loader**: `kiki_dcs::dcs_bios::json_loader::load_aircraft_controls()` resolves an aircraft variant via `AircraftAliases.json`, then loads all module JSONs into a flat `HashMap<String, ControlDef>`.
- **Telemetry Extraction**: `IngestCoordinator` uses loaded definitions for the telemetry pipeline. `DcsControlCatalog` decodes raw values over the same loaded map, behind the Core catalog boundary.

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

## Qualified metadata projection

Core owns immutable metadata and page types in
`crates/kiki-core/src/cockpit_metadata.rs`; `ControlCatalog` optionally supplies
that projection. The DCS adapter composes it from the complete loaded output
vectors and the aircraft-owned
[reviewed mapping](../../contracts/aircraft/f-14/cockpit-metadata.json).
Runtime supplies the F-14B projection through the stream broadcaster. The HTTP
handler reads only Core metadata. Simulation and unconfigured catalogs can
omit metadata.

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
