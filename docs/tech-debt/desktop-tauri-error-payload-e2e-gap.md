# Desktop Tauri Error Payload E2E Gap

## Status

Resolved

## Affected Modules

- `crates/kiki-desktop`
- `desktop/src/core`
- Tauri IPC boundary

## Impact

The desktop frontend now expects rejected Tauri commands to arrive as a
structured payload with `kind`, `code`, and `message`, but that contract is
only covered indirectly through Rust serialization tests and frontend wrapper
unit tests. A Tauri serialization change, command return-shape drift, or
transport quirk could silently collapse structured failures back into string
errors without a dedicated end-to-end test catching it.

## Why It Exists

Phase 5 of the unstructured-error migration introduced a structured desktop
error boundary and a frontend normalization wrapper, but the current desktop
test harness does not exercise a real rejected Tauri command end-to-end. The
change was shipped with narrower unit coverage so the migration could stay
scoped to the desktop error-boundary PR.

## Suggested Cleanup Direction

Add an integration test that invokes a command intentionally returning a
`DesktopCommandError` and assert that the JavaScript side receives a rejected
payload containing `kind`, `code`, and `message`. Keep at least one stable test
case pinned to a known code such as a validation failure so future Tauri or
desktop IPC refactors cannot change the error shape silently.

## Cleanup Trigger

Address this when changing the desktop command error payload shape, upgrading
Tauri across a major boundary, or adding more UI behavior that branches on
structured error fields.

## Priority

Medium

## Resolution

A contract test pair now pins the error payload shape from both sides:

- **Rust** (`crates/kiki-desktop/src/error.rs`):
  `serialization_produces_exact_contract_shape` asserts the serialized JSON
  contains exactly 3 keys (`kind`, `code`, `message`) with expected values.
- **TypeScript** (`desktop/src/__tests__/invoke.test.ts`): "error payload
  contract" suite normalizes the same 3-key shape and asserts all
  `DesktopErrorKind` variants are handled.

If either side changes the payload shape, the corresponding test breaks before
the drift reaches production. The Tauri IPC transport is a framework guarantee
that doesn't need a dedicated integration test.

## Related Docs

- [Rust review checks](../guidelines/review-rust.md)
- [kiki-desktop error boundary](../../crates/kiki-desktop/src/error.rs)
- [desktop invoke wrapper](../../desktop/src/core/invoke.ts)
- [desktop invoke tests](../../desktop/src/__tests__/invoke.test.ts)
