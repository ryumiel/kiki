# Contracts surface

## Two codegen pipelines

Kiki has two pipelines with disjoint authoritative inputs and generated outputs.
[ADR-020](../adr/contract-source-of-truth.md) fixes ownership; this guide owns
export registration, validation and regeneration procedures.

### Pipeline 1 — JSON-Schema → TypeScript and Rust

- **Inputs:** consumer-facing data contracts registered in
  [contracts/README.md](../../contracts/README.md). `generate-types.js` loads its
  listed URN schemas and generation entries, including native client/server
  projections. Numeric and null-dependent invariants remain runtime codec checks.
  A schema outside those lists has no generated mirror from this pipeline.
  `generate-enums.js` reads its named data files and the intent catalog, validates
  all four independent version owners, then emits their constants without fallback.
- **Outputs:** `scripts/codegen/generate-types.js` owns
  `{rio,desktop}/src/contracts/generated-types.ts`.
  `scripts/codegen/generate-enums.js` owns `rio/src/contracts/index.ts` and
  `crates/kiki-core/src/contracts/mod.rs`. The sibling `schema.rs` is handwritten.
- **Check:** `npm --prefix rio run generate:contracts -- --check` freshly generates
  and formats all four artifacts in private staging, then compares them with the
  repository. This command needs root `npm ci` and `rustfmt`; it does not compile
  the desktop app or process ts-rs artifacts.
- **Publish:** `npm --prefix rio run generate:contracts` explicitly publishes the
  normalized artifacts at their existing paths after successful staging.

### Pipeline 2 — Rust `#[derive(TS)]` → TypeScript

- **Inputs:** App and exporter share the Rust declarations in
  [kiki-desktop-contracts](../../crates/kiki-desktop-contracts/src/lib.rs).
  Core, Runtime and API retain their existing Rust import paths through re-exports.
  [contract_exports.rs](../../crates/kiki-desktop-contracts/src/contract_exports.rs)
  registers the roots. ts-rs discovers their generated dependencies. Keep inline
  annotations and schema-owned TypeScript references on the declarations.
- **Test exports:** without an explicit staging parent, the exporter writes to
  a unique, automatically cleaned `TempDir`. No automatic `#[ts(export)]` or
  repository-relative `export_to` attributes are used. Building with `--no-run`
  does not generate bindings.
- **Check:** `npm run validate:tsrs` runs the `kiki-desktop-contracts` library
  test executable with `typegen` enabled. This build graph contains the shared
  declarations and serialization dependencies. Runtime, VR and Desktop are
  outside the graph. The runner injects imports and formats the staged output
  before comparing it with `desktop/src/contracts/`.
- **Publish:** `npm run generate:tsrs` uses the same staging pipeline, then
  explicitly publishes normalized artifacts to `desktop/src/contracts/`.
- **Coverage:** iOS qualification uses the same registry through its Desktop
  library tests. The standalone exporter selects `aarch64-apple-darwin` on macOS.
  The Node runner preserves the inherited Cargo environment and target-directory
  setting.
- **Type verification:** `npm run typecheck:desktop` checks that cross-pipeline
  identifier references resolve.

### Staging, comparison and failure behavior

`scripts/codegen/staging.js` allocates a unique OS temporary directory per
invocation. Rust exports allocate their own empty child there; every root and
reachable dependency path is checked for absolute or parent traversal before the
first export. No invocation reuses a ts-rs output root, including within a process.
The Node parent waits for generation and normalization before removing only its
own directory.

Import injection and Biome formatting operate on explicit staged paths using the
repository configuration, with VCS ignore handling disabled for staging. Direct
`rustfmt` formats staged Rust files without traversing declared child modules;
Cargo workspace formatting is not part of codegen. Generator and formatter
failures propagate before publication. Check mode never writes or restores
repository artifacts, on success, drift or failure.

Inventory is the union of actual staged emissions and repository files carrying
the relevant generator banner within `desktop/src/contracts`, `rio/src/contracts`
and `crates/kiki-core/src/contracts`. Symlinks and unexpected staged files fail
closed. Comparison reports changed, missing, newly emitted and obsolete outputs;
Git checkout CRLF conversion is normalized for comparison. Each pipeline owns
only its artifacts, excluding handwritten siblings. Explicit publication removes
obsolete outputs belonging to that pipeline and refuses to overwrite an unowned
file. Publication is not a transaction across process or filesystem failure.

`npm run test:codegen` runs injector, enum-owner and staging regressions. Staging
tests intercept attempted repository writes/deletes, exercise drift, partial
failures and overlapping invocations, and assert subprocess destinations. Rust
regressions exercise unsafe root/dependency paths and independent export roots.
JS interception does not observe child-process filesystem calls; the Rust path
preflight and explicit formatter destinations cover those separate boundaries.

## Where each file lives

| File pattern | Owner pipeline |
|---|---|
| `contracts/*.schema.json`, `contracts/schemas/*.schema.json` | Pipeline 1 input only when named by `generate-types.js`; otherwise the registry names its readers |
| `{desktop,rio}/src/contracts/generated-types.ts` | Pipeline 1 output |
| `rio/src/contracts/index.ts`, `crates/kiki-core/src/contracts/mod.rs` | Pipeline 1 output |
| `desktop/src/contracts/<Name>.ts` with ts-rs banner | Pipeline 2 output |

Generated artifacts are committed conveniences, never edited by hand. Their
headers identify ownership; authoritative sources remain the Rust types and
JSON artifacts registered in [contracts/README.md](../../contracts/README.md).

## Cross-pipeline references — `#[ts(type = "…")]`

ts-rs emits override strings verbatim without imports. Each override MUST exactly
match the identifier produced by the JSON pipeline. A schema rename requires
same-PR updates to Rust override strings and the import map.

`tsc --noEmit` catches missing identifiers but cannot detect semantic drift such
as overriding a narrowed schema union with `string`; review must verify meaning.

## Post-codegen import injector

`scripts/codegen/inject-tsrs-imports.js` retains the static filename-to-identifier
map required by [ADR-020](../adr/contract-source-of-truth.md). It is import
authority, not auto-discovery from generated files. The ts-rs runner calls it in
private staging before formatting. JSON generation has no ts-rs post-step.

For each mapped file, the injector plans its `./generated-types` import. Non-empty
mapped files must exist; missing empty entries are distinct no-ops. Missing imports
are inserted. Authorized partial or duplicate imports are replaced with one
canonical map-authorized import. Unknown identifiers or unsupported import syntax
fail closed rather than being preserved or rewritten best-effort.

The standalone `npm run codegen:tsrs-imports` explicitly mutates existing exports;
prefer `generate:tsrs` for complete fresh regeneration. Its `-- --check` mode only
plans, failing for pending canonicalization or hard errors.
`KIKI_TSRS_IMPORTS_CONTRACTS_DIR` supplies an alternate directory for standalone
tests; `npm run test:codegen:tsrs-imports` covers the planner and fail-closed cases.
Changing the static map requires regeneration and fresh validation.

## Adding a new ts-rs event payload (checklist)

1. Add the struct to the owning desktop module's `contract_types.rs` with
   `#[derive(Serialize, Clone)]` and `#[cfg_attr(test, derive(TS))]`.
   Do not add automatic export or repository-relative export attributes.
2. Annotate cross-pipeline fields with `#[cfg_attr(test, ts(type = "<Identifier>"))]`, matching
   the JSON-generated identifier exactly.
3. Add conversion from the runtime snapshot and register the independent root in
   `contract_exports.rs`, preserving platform gates. Exported dependencies are
   discovered recursively; new independent roots need deliberate registration.
4. Add required imports to the static map in `inject-tsrs-imports.js`.
5. Run `npm run generate:tsrs`, then `npm run validate:tsrs` and
   `npm run typecheck:desktop`.
6. Commit the generated artifact with its Rust source and map changes. Removal of
   a root also requires explicit regeneration to remove obsolete owned files.

## References

- [ADR-019](../adr/wire-format-naming-convention.md) — wire-format snake_case.
- [ADR-020](../adr/contract-source-of-truth.md) — source-of-truth policy.
- [MAP.md](../../MAP.md) — pipeline and type navigation.
