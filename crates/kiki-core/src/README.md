# Core Module

## Purpose

`kiki-core` is the authoritative domain crate for Kiki. It owns the intent
catalog, contracts, context snapshots, routing rules, checklist and coaching
logic, and the pure data-model pieces that other wrappers build on.

Runtime services such as audio, PTT, bridge wiring, and desktop integration do
not live here; those moved to `kiki-runtime` and `kiki-desktop`.

## Configuration storage primitive

[`configuration_storage.rs`](configuration_storage.rs) supplies the stable-root
OS lock and protected same-directory atomic replacement used by the runtime
configuration authority. It selects no resource/domain behavior. The lock file
is never replaced or removed on release. Native
[namespace protection checks](configuration_storage/protection.rs) reject unsafe
owners, other-user mutation grants and replaceable ancestors before acquisition;
unavailable protection evidence fails closed. Unix sticky temporary ancestors
are supported. Windows DACL checks also protect inherited secret temporaries.
This excludes hostile actions by the same user or privileged administrators.
Precommit errors preserve authoritative
bytes; postreplacement directory durability diagnostics remain committed. Domain
validation, revision tokens and application results belong to
[`kiki-runtime`](../../kiki-runtime/README.md#configuration-authority).

## Public API / entry points

- `IntentCatalog`, `RecipientClass`, and `RoutingCategory` in `intents/`
- `AircraftDefinition` and aircraft loader in `aircraft/`
- `ContextSnapshotV2` in `context_v2.rs`
- Observed occurrence reducer, Binding and final-dispatch authority in
  `mission_context.rs`; [wire and transition semantics](../../../docs/ipc/core-rio.md#observed-mission-context)
  remain with the IPC owner.
- `ControlCatalog` and subscription `ControlValue` in `control_catalog.rs`
- Bounded captured-radio ledger, monotonic capture IDs and opaque history/replay
  cursor state in `transcript/radio.rs`, consumed under the WorldModel lock;
  [radio history IPC](../../../docs/ipc/core-rio.md#captured-radio-history-and-replay)
  owns the wire and qualification semantics.
- Fixed-reference normalization and horizontal true geometry in `navigation.rs`;
  [source/revision and query semantics](../../../docs/ipc/core-rio.md#fixed-references-and-relative-geometry)
  remain with the IPC owner.
- Checklist runner modules in `checklists/`
- Rule evaluation in `rules.rs`
- Contract helpers in `contracts/`

The checklist runner owns state transitions and the only approved automatic predicate. Runtime code supplies receipt-aware current evidence and owns pilot-action execution and feedback; the cross-process action shape is the consumer-facing [checklist action schema](../../../contracts/checklist-action.schema.json).

## Dependencies

- `tokio` — async synchronization primitives
- `serde` / `serde_json` — serialization and contract loading
- `jsonschema` — schema validation helpers
- `uuid` — stable identifiers for runtime-facing records
- `log` / `env_logger` — diagnostics

## Quickstart

This crate is consumed by `kiki-runtime`, `kiki-tools`, `kiki-headless`, and
other wrappers. There is no crate-local CLI in `kiki-core`; use
`crates/kiki-cli` for the Runtime-backed CLI and `crates/kiki-tools` for operational binaries.
