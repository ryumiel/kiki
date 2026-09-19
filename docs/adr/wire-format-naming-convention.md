# ADR-019: Wire-Format Naming Convention

## Context

The wire format mixed camelCase (from explicit `#[serde(rename)]` annotations and
manual string mappings) with snake_case (natural serde defaults). Domain fields from
Lua Export (`ias_kts`, `altitude_ft`, `phase_confidence`) already used snake_case.

New schemas for domain events (#80) needed a naming convention. Rather than continuing
the inconsistency, we chose to unify on snake_case — Rust's natural serde output.

## Decision

All JSON wire-format fields MUST use snake_case (Rust's natural serde serialization).

Rules:
1. No `#[serde(rename = "camelCase")]` annotations for wire-format conversion.
2. No `#[serde(rename_all = "camelCase")]` on structs emitted over the wire.
3. Contract schemas in `contracts/` use snake_case property keys.
4. Manual string mappings (e.g., HashMap key converters) are not used for casing.

Exceptions:
- **External protocol conformance:** Fields matching an external protocol's naming
  (e.g., VAICOM's `id_`, `type`, `mod`, `AM`, `FM`, `pMsgSender`).
- **Rust keyword avoidance:** `#[serde(rename = "type")]` when the wire field IS
  literally `type` (a Rust keyword).
- **Enum discriminator tags:** `#[serde(rename_all = "snake_case")]` on enum variants
  is fine — it produces snake_case, which is the target.

## Rationale

Rust's natural serialization gives the workspace one predictable convention
while retaining only externally required names.

## Rejected alternatives

No rejected alternatives were recorded in the source decision; this migration
does not infer any.

## Consequences

- Eliminates ~60 `#[serde(rename)]` annotations across 6 Rust files.
- Removes the `source_name()` manual mapping function.
- All wire-format fields are predictable from Rust field names.
- TypeScript types (codegen'd from schemas) use snake_case properties.
- No runtime logic changes — purely serialization format.

## Decision history

- 2026-04-21 — created — [PR #188](https://github.com/ryumiel/kiki/pull/188)
- 2026-09-19 — Restructured this record into the AFDS decision-record format — preserve its decision and history under the current documentation standard — [commit 6ff8113](https://github.com/ryumiel/kiki/commit/6ff8113ab8a5aad887245bf23a9cb1b573fdf136)
- 2026-09-19 — renamed from `adr-019-wire-format-naming-convention.md` — [migration commit 5b82bef](https://github.com/ryumiel/kiki/commit/5b82bef68a8e57112a27f57d03383cf21157bd66)
