# Core Architecture

## Ownership Boundary

`kiki-core` owns the runtime-agnostic domain layer for Kiki. The crate is the
authoritative home for:

- intent catalog loading, recipient and routing enums, and capability metadata
- aircraft definition loading and per-aircraft data types (`aircraft/` module)
- context snapshot types (`ContextSnapshot`, `ContextSnapshotV2`) and related
  validation/context helpers
- checklist and rule evaluation logic
- mission, transcript, overlay, session-log, config, path, and logging helpers
- contract loading and schema validation utilities used by higher layers

It does **not** own network listeners, HTTP/SSE, world-model aggregation,
process supervision, audio capture/mixing, or desktop integration. Those live
in `kiki-api`, `kiki-runtime`, `kiki-desktop`, and `kiki-dcs`.

### The `comms` Module

The `comms` module (`comms/types.rs`) provides the domain types and traits that
decouple `kiki-api` from protocol-specific crates:

- **Comms types**: `CommsRecipient`, `TransmissionEvent`, `VaicomSnapshot`,
  `MissionContext`, `PlayerInfo`, `CommsRadio`, and `ChannelPreset` model
  the VAICOM domain without protocol coupling.
- **`BiosMemorySource` trait**: Abstracts DCS-BIOS memory access for
  delta-streaming in `kiki-api`. `DcsBiosParser` in `kiki-dcs` implements
  this trait; the API layer depends only on the trait.

## Data Flow

```text
contracts/ (including contracts/intents/ + contracts/aircraft/)
                ↓
contract helpers / IntentCatalog / AircraftDefinition / ChecklistRuntime
                ↓
ContextSnapshotV2 + routing + validation types
                ↓
rules / overlay / transcript / session-log utilities
                ↓
kiki-api / kiki-runtime / kiki-tools consumers
```

## Key Decisions

- **Keep the core pure**: crate APIs stay reusable from desktop, headless,
  API, and tooling surfaces without dragging in platform or transport code.
- **`ContextSnapshotV2` is the canonical telemetry shape**: higher layers may
  merge external sources, but the stable snapshot and phase heuristics live
  here.
- **Separate speech grammar from execution routing**:
  `RecipientClass` models grammar groupings, while `RoutingCategory` models
  execution and validation behavior.

## Non-Obvious Constraints

- Default loaders rely on `paths.rs` and repository/install layout helpers to
  find `contracts/intents/`, `contracts/`, and app data locations.
- Contract and catalog helpers intentionally fail fast on malformed JSON or
  missing required fields so higher layers do not run against partial domain
  data.
- Types in this crate are shared widely, so serialization shape and public enum
  names form part of the cross-crate compatibility surface.

## Failure Modes And Observability

- Missing or invalid `contracts/intents/` or `contracts/` data surfaces as
  startup or test failures during catalog/schema loading.
- Rule and checklist logic is deterministic and side-effect free; callers own
  timing, retries, and user-facing feedback.
- Structured logging, transcript records, and session-log helpers are provided
  here, while transport-specific reporting remains outside this crate.
