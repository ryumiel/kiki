# ADR-009: Aircraft Data Architecture

## Context

F-14-specific data is scattered across Rust constants, JSON intent definitions, test fixtures, and implicit assumptions in ~15 files across 6 crates. This causes three concrete problems:

1. **TX slot mapping bug** — `context.rs` maps TX1→`radio[0]`, TX2→`radio[1]`, TX3→`radio[2]` positionally. The F-14's VAICOM chunk 2 radio array includes ICS (device 2) via Lua `pairs()` iteration in non-deterministic order. When ICS lands at index 0, TX1 talks to the intercom instead of the UHF radio.

2. **Triple source of truth** — Jester commands were defined in `commands.rs` (23 constants), `intent_definitions/jester.json` (21 intents), and `shared/schemas/jester-intents.json` (22 intents). Silent divergence risk across three files. Resolved in Phase 2: constants moved to `contracts/aircraft/f-14/commands.json`, `shared/schemas/jester-intents.json` deleted.

3. **No aircraft abstraction** — Aircraft identity uses substring matching (`id.contains("f-14")`). Device IDs, radio properties, and copilot config are hardcoded with no path to supporting a second aircraft.

## Decision

Introduce per-aircraft JSON definition files in `contracts/aircraft/{id}/` as the single source of truth for aircraft-specific data. Use device-ID-based TX mapping instead of positional radio indexing. Roll out in independently shippable phases:

- **Phase 0** — Expand CI test coverage to `cargo test --workspace` (safety net).
- **Phase 1** — Create `contracts/aircraft/f-14/definition.json`, add `kiki-core::aircraft` module with `AircraftDefinition` struct and loader, fix TX mapping via device-ID lookup, move DCS-BIOS catalog to `contracts/aircraft/f-14/`.
- **Phase 2** — Externalize command constants from `commands.rs` to `contracts/aircraft/f-14/commands.json`, merge the triple source of truth.
- **Phase 3** — Restructure into `contracts/intents/` with aircraft-aware hierarchy.
- **Phase 4** (optional) — Per-aircraft PTT bindings in user config.

Key design choices:
- `AircraftDefinition::load(aircraft_type_id)` matches case-insensitively against a `variants` list (exact match, no substring).
- `resolve_tx_device_id(slot)` maps TX slots to device IDs from the definition's `tx_assignment` map.
- `CommsRadio` carries `device_id: Option<u32>` propagated from VAICOM `RadioInfo.deviceid`.
- `WorldModel` stores `aircraft_definition: Option<AircraftDefinition>`, loaded once when chunk 2 aircraft ID resolves.
- Runtime TX mapping falls back to positional indexing when no aircraft definition is loaded (non-F-14 aircraft).

## Rationale

Per-aircraft definitions remove scattered F-14 assumptions while correcting
the non-deterministic radio mapping at its source.

## Rejected alternatives

- **Big-bang single PR** — All changes in one PR. Rejected: massive review burden (~30+ files across 6 crates), all-or-nothing rollback, merge conflict risk with concurrent work — 2026-03-15.
- **TX-only fix with hardcoded device-ID lookup** — Fix the symptom without the abstraction. Rejected: adds another hardcoded F-14 assumption, doesn't address divergence risk, compounds tech debt for future aircraft or radio changes — 2026-03-15.

## Consequences

- TX1 deterministically resolves to device 3 (AN/ARC-159 UHF) regardless of `pairs()` iteration order.
- Aircraft data has a single source of truth in `contracts/aircraft/f-14/definition.json`.
- The JSON schema is cheap to evolve for future aircraft without Rust code changes.
- All phases (0–4) delivered in a single PR; the scattered F-14 data is fully consolidated into
  `contracts/aircraft/` and `contracts/intents/`.

## Decision history

- 2026-03-15 — created — [PR #12](https://github.com/ryumiel/kiki/pull/12)
- 2026-09-19 — Restructured this record into the AFDS decision-record format — preserve its decision and history under the current documentation standard — [commit 6ff8113](https://github.com/ryumiel/kiki/commit/6ff8113ab8a5aad887245bf23a9cb1b573fdf136)
- 2026-09-19 — renamed from `adr-009-aircraft-data-architecture.md` — [migration commit 5b82bef](https://github.com/ryumiel/kiki/commit/5b82befc7a50c5b0e2629ac392c0fe0383843baf)
