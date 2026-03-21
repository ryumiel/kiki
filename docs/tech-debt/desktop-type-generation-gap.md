# Desktop Frontend Type Generation Gap

## Status

Resolved

## Affected Modules

- `desktop/src/core/coreApi.ts`
- `desktop/src/types/`
- `contracts/unified-state.schema.json`

## Impact

TypeScript interfaces for `UnifiedState`, `CommsState`, `RadioState`, and related types in `desktop/src/core/coreApi.ts` are hand-written duplicates of the Rust structs and JSON schemas in `contracts/`. These can silently drift from the backend — the compiler won't catch mismatches because the frontend types are independent declarations, not generated from a shared source.

The `rio/` agent service already has generated types via `scripts/generate-contracts.js`, but the desktop frontend was not included in that code generation pipeline.

## Why It Exists

The desktop frontend was built before the contract generation pipeline was mature. Hand-written types were faster during rapid iteration. The generation script targets `rio/src/contracts/index.ts` only; extending it to desktop was deferred.

## Suggested Cleanup Direction

1. Extend `scripts/generate-contracts.js` to also emit TypeScript types for the desktop frontend at `desktop/src/contracts/generated.ts`.
2. Alternatively, adopt `typeshare` or `ts-rs` to derive TypeScript types directly from Rust structs via proc-macro attributes.
3. Replace hand-written interfaces in `coreApi.ts` and `types/` with imports from the generated module.
4. Add a CI validation step that checks generated types are up-to-date.

## Resolution

The codegen pipeline (`scripts/codegen/generate-types.js`) was extended to emit
`desktop/src/contracts/generated-types.ts` alongside the existing rio output.
Hand-written types in `desktop/src/core/coreApi.ts` were replaced with imports
from the generated module. The `unified-state.schema.json` was strengthened with
typed `$defs` for `missionContext`, `playerInfo`, `commsRadio`, `recipientInfo`,
and `audioHealthSnapshot`, and `comms` was removed from `required` to match the
actual `skip_serializing_if` behavior. CI `--check` mode covers the new desktop
output file.

## Priority

Medium

## Related Docs

- [docs/tech-debt/desktop-tauri-error-payload-e2e-gap.md](desktop-tauri-error-payload-e2e-gap.md)
- [docs/roadmap/ci-and-contract-confidence.md](../roadmap/ci-and-contract-confidence.md)
- [contracts/unified-state.schema.json](../../contracts/unified-state.schema.json)
