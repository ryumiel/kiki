# Exact-Match-Only IPC Version Checking

## Affected Modules

- `contracts/`
- `crates/kiki-runtime`
- `crates/kiki-dcs`
- `rio/`

## Impact

The WebSocket handshake between Core and Rio already performs exact-match version checking — both sides disconnect with a diagnostic message when the contract version does not match. However, the compatibility policy is strictly exact-match only. There is no semantic versioning range, no minor-version backwards compatibility, and no mechanism for graceful degradation when one side is slightly ahead. If the contract version is ever incremented, all components must be updated simultaneously or they will refuse to connect.

## Why It Exists

Core and Rio are currently always deployed together from the same build, so exact-match is sufficient today. Semantic version negotiation was deferred because there is no independent release cadence for the two sides.

## Status update

Partially addressed. The WebSocket mismatch path now emits a `RioEnvelope::Shutdown { reason: "version_mismatch" }` envelope followed by a graceful Close frame (see [docs/ipc/core-rio.md](../ipc/core-rio.md) §"Graceful Shutdown Envelope"). Rio latches its reconnect loop on the fatal reason, stops burning backoff cycles, and emits a pilot-facing transcript signalling that an operator restart is required. Rio also performs a defensive client-side version check on the server handshake as belt-and-suspenders.

What still remains:

- Range-based compatibility policy (exact-match only today).
- Graceful degradation / capability subsetting when one side is slightly ahead.

## Suggested Cleanup Direction

- Define a compatibility policy (e.g., exact major version, compatible minor range).
- Replace the exact-match check with range-based compatibility evaluation.

## Cleanup Trigger

This debt should be addressed when Core and Rio can be updated independently (e.g., separate release artifacts), or when the contract version is incremented past the initial value.

## Priority

Low

## Related Docs

- [docs/ipc/core-rio.md](../ipc/core-rio.md)
- [docs/arch/rio-boundary.md](../arch/rio-boundary.md)
