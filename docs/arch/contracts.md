# Contracts surface

## Two codegen pipelines

Kiki has two TypeScript codegen pipelines, with disjoint inputs and
outputs. [ADR-020](../adr/contract-source-of-truth.md) fixes which type belongs to which pipeline; this doc
is the operational reference.

### Pipeline 1 — JSON-Schema → TypeScript

- **Inputs:** a subset of the consumer-facing data-contract tier registered
  in [contracts/README.md](../../contracts/README.md).
  `scripts/codegen/generate-types.js` compiles only the schemas its own two
  lists name: the URN schemas it loads for `$ref` resolution and the
  generation entries, plus the native schema client/server definitions for
  `NativeClientMessage` and `NativeServerMessage`. Native enum conditionals
  become discriminated type variants; numeric and null-dependent invariants
  remain runtime codec assertions. `scripts/codegen/generate-enums.js` reads the intent
  catalog under `contracts/intents/` plus the data files it names. It requires
  the envelope, stream-frame, delta, and unified-state version owners declared
  in [contracts/README.md](../../contracts/README.md), then emits their
  independent constants without fallback values. A schema
  outside those lists (for example `tool-request.schema.json`) has no
  generated mirror from this pipeline, and the drift check below does not
  cover it.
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
- **Version-owner proof:** the enum-generator regression suite independently
  changes each required version owner and rejects invalid values before it writes
  generated output. The normal codegen regression-test entrypoint runs this
  suite; see [Running Tests](../getting-started.md#running-tests) for its use.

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
- **Post-step:** `scripts/codegen/inject-tsrs-imports.js` applies
  the required `import type { … } from "./generated-types";` lines
  (see below).
- **CI verification:** `npm run typecheck:desktop` fails if any
  `#[ts(type)]` references a missing identifier.

## Where each file lives

| File pattern | Owner pipeline |
|---|---|
| `contracts/*.schema.json`, `contracts/schemas/*.schema.json` | Pipeline 1 input only when `scripts/codegen/generate-types.js` names the file in its lists; otherwise no codegen pipeline, and [contracts/README.md](../../contracts/README.md) names the tier and readers |
| `{desktop,rio}/src/contracts/generated-types.ts` | Pipeline 1 output |
| `desktop/src/contracts/<Name>.ts` (single struct per file) | Pipeline 2 output |

Generated files are not edited by hand. The header comment in each
generated file states this.

## Cross-pipeline references — `#[ts(type = "…")]`

ts-rs structs reference JSON-Schema-pipeline identifiers via
`#[ts(type = "Name")]`. The string is emitted verbatim into the
generated `.ts` file with no `import`. The post-codegen import
injector script applies the matching `import type` line.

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
  ts-rs-emitted filename to the identifiers it references. [ADR-020](../adr/contract-source-of-truth.md)
  documents the trade-off (deferred auto-discovery). This map is the
  import authority; generated files do not discover or preserve
  additional `./generated-types` identifiers on their own.
- **Behavior:** for each mapped file, the injector plans the required
  `./generated-types` import from the static map. A non-empty mapped
  file must exist; if it is missing, the injector fails. Empty map
  entries require no import, and a missing empty entry is logged as a
  distinct no-op instead of a hard failure.
- **Canonicalization:** in normal mode, a file with no
  `./generated-types` import gets one canonical import. Existing
  partial or duplicate imports whose identifiers are all authorized
  by that file's map entry are replaced with exactly one map-authorized
  import. The canonical identifier list comes from the static map.
- **Fail-closed cases:** an existing `./generated-types` import that
  names an identifier outside the file's map entry fails as stale
  generated-file drift. Unsupported `./generated-types` import syntax
  also fails instead of being rewritten best-effort.
- **When it runs:**
  - As the final step of `node scripts/codegen/index.js` (covers the
    common rio codegen path).
  - As a standalone `npm run codegen:tsrs-imports` (manual entry for
    the `cargo test -p kiki-desktop` flow that triggers ts-rs
    export).
- **Standalone check:** `npm run codegen:tsrs-imports -- --check`
  performs the same planning without writing files. It exits non-zero
  when any file needs insertion or canonicalization, or when any
  hard-error case above is present.
- **Test override:** `KIKI_TSRS_IMPORTS_CONTRACTS_DIR` points the
  standalone injector at an alternate contracts directory for tests.
  Normal mode writes to that directory; `--check` only plans against it.
- **Focused tests:** `npm run test:codegen:tsrs-imports` covers the
  injector's planner, check-mode, canonicalization, and fail-closed
  edge cases.
- **Adding a new identifier:** edit the static map in the script.
  The next injector run applies the canonical import, and the check
  route verifies that committed ts-rs outputs already match it.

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
6. Run `npm run codegen:tsrs-imports` (required) to apply the
   matching `import type` line after the ts-rs banner, or to
   canonicalize an existing partial or duplicate `./generated-types`
   import to the single import authorized by the static map. The next
   `node scripts/codegen/index.js` run also performs the injection as
   a post-step, but for a same-PR commit you must run the injector
   before staging.
7. Run `npm run codegen:tsrs-imports -- --check` to verify the
   committed ts-rs outputs already match the static map. A missing
   required mapped file, an unmapped `./generated-types` identifier,
   unsupported `./generated-types` import syntax, or pending
   insertion/canonicalization fails this check.
8. Run `npm run typecheck:desktop` to verify all referenced
   identifiers resolve.
9. Commit the new payload `.ts` file together with the Rust source.

## References

- [ADR-019](../adr/wire-format-naming-convention.md) — wire-format snake_case.
- [ADR-020](../adr/contract-source-of-truth.md) — contract source-of-truth policy.
- [MAP.md](../../MAP.md) — index of where types and pipelines live.
