# Exact-Match-Only IPC Version Checking

## Status

Accepted debt

## Affected Modules

- `contracts/`
- `crates/kiki-runtime`
- `crates/kiki-dcs`
- `rio/`

## Impact

The WebSocket handshake between Core and the Agent Service already performs exact-match version checking — both sides disconnect with a diagnostic message when the contract version does not match. However, the compatibility policy is strictly exact-match only. There is no semantic versioning range, no minor-version backwards compatibility, and no mechanism for graceful degradation when one side is slightly ahead. If the contract version is ever incremented, all components must be updated simultaneously or they will refuse to connect.

## Why It Exists

Core and the Agent Service are currently always deployed together from the same build, so exact-match is sufficient today. Semantic version negotiation was deferred because there is no independent release cadence for the two sides.

## Suggested Cleanup Direction

- Define a compatibility policy (e.g., exact major version, compatible minor range).
- Replace the exact-match check with range-based compatibility evaluation.
- Surface the version mismatch diagnostic to the operator through the health or overlay pipeline, not just the WebSocket close reason.

## Cleanup Trigger

This debt should be addressed when Core and the Agent Service can be updated independently (e.g., separate release artifacts), or when the contract version is incremented past the initial value.

## Priority

Low

## Related Docs

- [docs/ipc/core-agent.md](../ipc/core-agent.md)
- [docs/arch/agent-service-boundary.md](../arch/agent-service-boundary.md)
