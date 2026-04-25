# ADR-020: Contract Source-of-Truth Policy

## Status

Accepted

## Context

Extends ADR-019 (wire-format snake_case). ADR-019 fixed how fields are
named on the wire; this ADR fixes where each wire-format type *lives*.

Two codegen pipelines coexist:

1. **JSON-Schema → TypeScript** — schemas in `contracts/*.schema.json`
   are compiled by `scripts/codegen/generate-types.js` (json-schema-to-
   typescript) into `desktop/src/contracts/generated-types.ts` and
   `rio/src/contracts/generated-types.ts`. Authoritative for shapes
   that originate as data or are shared with the SSE / HTTP API
   surface (intents, checklists, telemetry frames, unified state).
2. **Rust `#[derive(TS)]` → TypeScript** — ts-rs emits one `.ts` file
   per Rust struct. Authoritative for shapes that originate in Rust
   code and only cross the Tauri IPC boundary (error envelopes, event
   payloads).

Without a policy, the same type could be defined in both pipelines.
Issue #80 introduced three Tauri event payloads that reference Rust
enums (`FlightPhase`, `PowerState`) and JSON-Schema types
(`MissionContext`, `PlayerInfo`, `CommsRadio`, `RecipientInfo`,
`SourceStatus`) — forcing the question.

## Decision

1. Rust structs with `#[derive(TS)]` are the authoritative source of
   truth for code-originated cross-boundary types — Tauri event
   payloads and error envelopes.
2. JSON Schema in `contracts/` remains authoritative for data- or
   config-originated types — intents, checklists, capability streams,
   SSE telemetry frames, unified state.
3. ts-rs derives live only in `kiki-desktop`. Not in `kiki-core`,
   `kiki-api`, or `kiki-runtime`. Other crates that need to reference
   a type that crosses the IPC boundary expose it via re-export from
   a facade (e.g., `kiki-runtime` re-exports `kiki-api` types).
4. Cross-pipeline references use `#[ts(type = "…")]` with strings
   that match the TypeScript identifier produced by the JSON-Schema
   pipeline exactly. Renames in `contracts/*.schema.json` require
   same-PR updates to `#[ts(type)]` strings.

## Consequences

- Cross-pipeline rename = both-side update in the same PR. No grace
  period.
- The post-codegen import injector (`scripts/codegen/inject-tsrs-imports.js`)
  is required: ts-rs emits override strings verbatim with no
  `import` line, so a separate step prepends `import type { … } from
  './generated-types'` into each ts-rs-emitted file.
- `tsc --noEmit` (`npm run typecheck:desktop`) catches missing or
  misspelled identifiers at CI time.
- `tsc` does not catch *semantic* drift: `#[ts(type = "string")]`
  would silently typecheck even if the JSON-Schema pipeline narrows
  the same field to a union. Reviewers must verify identifier
  matches.
- Other crates that need to reference a kiki-desktop event payload
  in Rust (very rare — payloads are sink-only) must take a
  kiki-desktop dep. Today nothing does.

## Alternatives considered

- **Single pipeline, ts-rs everywhere:** rejected — would require
  every JSON-Schema type to gain a Rust mirror struct, doubling the
  hand-written-type surface for shapes that already exist as schemas.
- **Single pipeline, JSON-Schema everywhere:** rejected — error
  envelopes, event payloads, and other code-originated shapes would
  need hand-maintained schemas that drift from Rust. ts-rs's
  derive-based approach removes that drift cost where the source of
  truth is Rust.
- **Auto-discovered import injection (TS compiler API):** deferred —
  the static map in `scripts/codegen/inject-tsrs-imports.js` has 5
  file keys today (3 with non-empty identifier lists, 2 reserved as
  no-ops for ts-rs-emitted error envelopes that import nothing);
  auto-discovery is more code than the problem warrants. Revisit if
  the table grows past ~10 active entries.

## References

- [ADR-019](adr-019-wire-format-naming-convention.md) — wire-format
  snake_case naming convention. This ADR extends it.
- [docs/arch/contracts.md](../arch/contracts.md) — operational detail
  (filenames, commands, identifier table).
- Issue [#80](https://github.com/ryumiel/kiki/issues/80) — domain-scoped Tauri events (the implementation that
  forced this decision).
- Issue [#79](https://github.com/ryumiel/kiki/issues/79) — architectural precursor (ts-rs introduction).
