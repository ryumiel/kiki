# Stream Comms Schema Loose Typing

## Status

Accepted debt

## Affected Modules

- `contracts/schemas/state-comms-payload.schema.json`
- `crates/kiki-api/src/stream.rs` (`emit_state()`)
- `rio/src/contracts/generated-types.ts` (generated `StateCommsPayload`)

## Impact

`state-comms-payload.schema.json` uses `additionalProperties: true` for comms
sub-objects (`mission`, `player`, radio items, recipient items), producing
generated TypeScript types with `{ [k: string]: unknown }`. This is inconsistent
with `unified-state.schema.json`, which now has typed `$defs` for the same
structures. Both schemas consume the same Rust `comms_response_data()` function,
so the wire format is identical — only the schema strictness differs.

Additionally, `state-comms-payload.schema.json` declares `comms` as
`["object", "null"]` while `unified-state.schema.json` uses `"object"`
(absent-or-present, never null). The `null` case exists because `emit_state()`
in `stream.rs` falls back to `Value::Null` when `serde_json::to_value()` fails.
This fallback is questionable — emitting `comms: null` forces downstream
consumers to special-case null and makes the schema looser than necessary.

## Why It Exists

The stream-frame schema was written before the unified-state schema was
tightened with typed `$defs`. The `Value::Null` fallback in `emit_state()` was a
defensive choice to avoid dropping frames entirely on serialization failure.

## Suggested Cleanup Direction

1. Add typed `$defs` to `state-comms-payload.schema.json` matching (or `$ref`-ing)
   the definitions in `unified-state.schema.json` for `missionContext`,
   `playerInfo`, `commsRadio`, and `recipientInfo`.
2. Remove the `Value::Null` fallback in `emit_state()` — on serialization
   failure, log the error and skip the comms frame instead of emitting
   `comms: null`.
3. Change `comms` type from `["object", "null"]` to `"object"` for consistency
   with `unified-state.schema.json`.
4. Verify generated `StateCommsPayload` TypeScript types gain typed sub-fields.

## Cleanup Trigger

When stream-frame comms types are next consumed by a new feature, or as a
standalone schema consistency cleanup.

## Priority

Low

## Related Docs

- [docs/tech-debt/desktop-type-generation-gap.md](desktop-type-generation-gap.md)
- [contracts/unified-state.schema.json](../../contracts/unified-state.schema.json)
- [contracts/schemas/state-comms-payload.schema.json](../../contracts/schemas/state-comms-payload.schema.json)
