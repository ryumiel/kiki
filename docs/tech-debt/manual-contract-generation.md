# Manual Contract Code Generation

## Status

Accepted debt

## Affected Modules

- `scripts/generate-contracts.js`
- `rio/src/contracts/index.ts` (generated output)
- `crates/kiki-core/src/contracts/mod.rs` (generated output)
- `contracts/` (source data)

## Impact

The dual-language code generation script (`scripts/generate-contracts.js`) must be run manually via `npm run generate:contracts` whenever contract data changes. Developers can forget to re-run it, leading to stale generated code that drifts from the source contracts. The `validate:contracts` CI job catches some drift but does not auto-fix it and cannot detect all forms of staleness.

## Why It Exists

The generator was built as a standalone Node.js script for simplicity. Integrating it into Rust's `build.rs` would require Node.js as a build dependency for the Rust toolchain, which was considered undesirable. A Rust-native generator was not prioritized.

## Suggested Cleanup Direction

Option A: Add a CI job that runs `generate-contracts.js` and fails if the output differs from committed files (a "check-generated-is-fresh" pattern).

Option B: Adopt `typeshare` or `ts-rs` for Rust → TypeScript type derivation via proc-macro attributes, eliminating the need for a separate generation step for type shapes. Keep the script for intent catalog and const array generation only.

Option C: Integrate the generator into a `build.rs` in `kiki-core` by invoking `node` as a build-time command (requires Node.js in the build environment).

Option A is the lowest-risk approach and can be done immediately.

## Cleanup Trigger

When contract data next changes and the generated files are accidentally committed stale, or when the "CI and Contract Confidence" roadmap item addresses TypeScript state type codegen.

## Priority

Medium

## Related Docs

- [docs/roadmap/ci-and-contract-confidence.md](../roadmap/ci-and-contract-confidence.md)
- [contracts/](../../contracts/)
