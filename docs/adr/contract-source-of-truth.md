# ADR-020: Contract Source-of-Truth Policy

## Context

Extends [ADR-019](wire-format-naming-convention.md) (wire-format snake_case). [ADR-019](wire-format-naming-convention.md) fixed how fields are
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

## Rationale

Keeping each cross-boundary type in its natural authoritative pipeline avoids
parallel definitions while making cross-pipeline references explicit.

## Rejected alternatives

- **Single pipeline, ts-rs everywhere:** rejected — would require
  every JSON-Schema type to gain a Rust mirror struct, doubling the
  hand-written-type surface for shapes that already exist as schemas — 2026-04-25.
- **Single pipeline, JSON-Schema everywhere:** rejected — error
  envelopes, event payloads, and other code-originated shapes would
  need hand-maintained schemas that drift from Rust. ts-rs's
  derive-based approach removes that drift cost where the source of
  truth is Rust — 2026-04-25.
- **Auto-discovered import injection (TS compiler API):** deferred —
  the static map in `scripts/codegen/inject-tsrs-imports.js` has 5
  file keys today (3 with non-empty identifier lists, 2 reserved as
  no-ops for ts-rs-emitted error envelopes that import nothing);
  auto-discovery is more code than the problem warrants. Revisit if
  the table grows past ~10 active entries — 2026-04-25.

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

## Decision history

- 2026-05-16 — created — [PR #198](https://github.com/ryumiel/kiki/pull/198)
- 2026-09-19 — Restructured this record into the AFDS decision-record format — preserve its decision and history under the current documentation standard — [commit 6ff8113](https://github.com/ryumiel/kiki/commit/6ff8113ab8a5aad887245bf23a9cb1b573fdf136)
- 2026-09-19 — renamed from `adr-020-contract-source-of-truth.md` — [migration commit 5b82bef](https://github.com/ryumiel/kiki/commit/5b82befc7a50c5b0e2629ac392c0fe0383843baf)

## Related

- [ADR-019](wire-format-naming-convention.md)
- [contracts architecture](../arch/contracts.md)
- [Issue #80](https://github.com/ryumiel/kiki/issues/80)
- [Issue #79](https://github.com/ryumiel/kiki/issues/79)
