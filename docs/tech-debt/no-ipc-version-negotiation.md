# Exact-Match-Only IPC Version Checking

## Affected Modules

- `contracts/`
- `crates/kiki-runtime`
- `crates/kiki-dcs`
- Core WebSocket clients

## Impact

Core requires an exact contract version on its WebSocket handshake.
Clients with a different version cannot connect, even for compatible changes.

## Why It Exists

An exact check gives the Core protocol one unambiguous schema. Standalone
Go Rio and native clients negotiate optional [voice features](../ipc/rio-voice-v3.md)
on a different connection. Those features cannot relax Core version checks.

## Status update

Core can report `version_mismatch` before closing the connection. See the
[Core IPC guide](../ipc/core-rio.md) for the shutdown sequence.

What still remains:

- Range-based compatibility policy (exact-match only today).
- Graceful degradation / capability subsetting when one side is slightly ahead.

## Suggested Cleanup Direction

- Define a compatibility policy (e.g., exact major version, compatible minor range).
- Replace the exact-match check with range-based compatibility evaluation.

## Cleanup Trigger

Revisit before changing the Core contract version or supporting mixed releases of direct Core clients.

## Priority

Low

## Related Docs

- [docs/ipc/core-rio.md](../ipc/core-rio.md)
- [docs/arch/rio-boundary.md](../arch/rio-boundary.md)
