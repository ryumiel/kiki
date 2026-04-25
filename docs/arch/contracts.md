# Contracts surface

## Two codegen pipelines

Kiki has two TypeScript codegen pipelines, with disjoint inputs and
outputs. ADR-020 fixes which type belongs to which pipeline; this doc
is the operational reference.

### Pipeline 1 — JSON-Schema → TypeScript

- **Source of truth:** `contracts/*.schema.json`,
  `contracts/schemas/*.schema.json`.
- **Generators and their outputs:**
  - `scripts/codegen/generate-types.js` (uses
    [json-schema-to-typescript](https://github.com/bcherny/json-schema-to-typescript))
    → `rio/src/contracts/generated-types.ts`,
    `desktop/src/contracts/generated-types.ts`,
    `rio/src/contracts/index.ts`.
  - `scripts/codegen/generate-enums.js` (enum mirrors) →
    `crates/kiki-core/src/contracts/mod.rs` plus enum const tables
    appended into the same `generated-types.ts` files above.
- **Run command:**
  ```bash
  node scripts/codegen/index.js
  # or, equivalently, from rio/:
  npm --prefix rio run generate:contracts
  ```
- **Drift check (CI):** `node scripts/codegen/index.js --check`.

### Pipeline 2 — Rust `#[derive(TS)]` → TypeScript

- **Source of truth:** Rust structs in `kiki-desktop` annotated with
  `#[derive(TS)]` and `#[ts(export)]`.
- **Generator:** `ts-rs`, invoked transparently when
  `cargo test -p kiki-desktop` runs. Emits one `.ts` file per
  annotated struct.
- **Output directory:** `desktop/src/contracts/` (e.g.,
  `DesktopErrorKind.ts`, `ConnectivityChangedPayload.ts`).
- **Trigger:** any `cargo test -p kiki-desktop` run, or
  `cargo test -p kiki-desktop --no-run`.
- **Post-step:** `scripts/codegen/inject-tsrs-imports.js` prepends
  `import type { … } from './generated-types';` lines (see below).
- **CI verification:** `npm run typecheck:desktop` fails if any
  `#[ts(type)]` references a missing identifier.

## Where each file lives

| File pattern | Owner pipeline |
|---|---|
| `contracts/*.schema.json` | Pipeline 1 input |
| `contracts/schemas/*.schema.json` | Pipeline 1 input |
| `{desktop,rio}/src/contracts/generated-types.ts` | Pipeline 1 output |
| `desktop/src/contracts/<Name>.ts` (single struct per file) | Pipeline 2 output |

Generated files are not edited by hand. The header comment in each
generated file states this.

## Cross-pipeline references — `#[ts(type = "…")]`

ts-rs structs reference JSON-Schema-pipeline identifiers via
`#[ts(type = "Name")]`. The string is emitted verbatim into the
generated `.ts` file with no `import`. The post-codegen import
injector script prepends the matching `import type` line.

### Identifier governance rule

The override string MUST exactly match the TypeScript identifier
produced by the JSON-Schema pipeline. Renames in
`contracts/*.schema.json` require same-PR updates to all
`#[ts(type = …)]` strings that referenced the old name.

This rule is enforced at PR review and at `tsc --noEmit` time. `tsc`
catches missing identifiers but not semantic drift (e.g.,
`#[ts(type = "string")]` typechecks even if the schema narrows to a
union).

## Post-codegen import injector

- **Script:** `scripts/codegen/inject-tsrs-imports.js`.
- **Static identifier map:** the script holds a table mapping each
  ts-rs-emitted filename to the identifiers it references. ADR-020
  documents the trade-off (deferred auto-discovery).
- **Behavior:** for each entry, if the file exists and lacks a
  matching `import type { … } from './generated-types';` line, the
  script prepends one. Idempotent.
- **When it runs:**
  - As the final step of `node scripts/codegen/index.js` (covers the
    common rio codegen path).
  - As a standalone `npm run codegen:tsrs-imports` (manual entry for
    the `cargo test -p kiki-desktop` flow that triggers ts-rs
    export).
- **Adding a new identifier:** edit the static map in the script.
  The next codegen run prepends the new import.

## Adding a new ts-rs event payload (checklist)

1. Add a new struct in `crates/kiki-desktop/src/events.rs` with
   `#[derive(Serialize, Clone, TS)]`, `#[ts(export)]`, and
   `#[ts(export_to = "../../../desktop/src/contracts/")]`.
2. For each Rust field that maps to a JSON-Schema-generated type,
   annotate with `#[ts(type = "<Identifier>")]` matching the name in
   `desktop/src/contracts/generated-types.ts`.
3. Add a `From<&Snapshot>` impl to convert from the kiki-runtime
   snapshot to the payload struct.
4. Add the new filename and its identifier list to the static map in
   `scripts/codegen/inject-tsrs-imports.js`.
5. Run `cargo test -p kiki-desktop` to trigger ts-rs export. The
   ts-rs banner-only file is emitted **without** the `import type`
   line.
6. Run `npm run codegen:tsrs-imports` (required) to prepend the
   matching `import type` line. The next `node scripts/codegen/index.js`
   run also performs the injection as a post-step, but for a same-PR
   commit you must run the injector before staging — `tsc --noEmit`
   in CI rejects the un-injected file.
7. Run `npm run typecheck:desktop` to verify all referenced
   identifiers resolve.
8. Commit the new payload `.ts` file together with the Rust source.

## References

- [ADR-019](../adr/adr-019-wire-format-naming-convention.md) — wire-format snake_case.
- [ADR-020](../adr/adr-020-contract-source-of-truth.md) — contract source-of-truth policy.
- [MAP.md](../../MAP.md) — index of where types and pipelines live.
