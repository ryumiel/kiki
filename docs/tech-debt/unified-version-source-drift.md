# Unified Version Source Drift

## Affected Modules

- `contracts/`
- `crates/kiki-core/src/contracts/`
- `crates/kiki-api/src/`
- `rio/src/core/`
- `docs/ipc/`

## Impact

Version fields are not consistently derived from one source of truth. Generated Core/Rio contract
constants use the contract version, while some unified-state defaults and IPC examples still carry
independent literal versions. That makes it easy for docs, fixtures, and fallback state to drift
from the authoritative contract version. Two constants govern the wire surfaces today:
`CONTRACT_VERSION`, generated into `crates/kiki-core/src/contracts/mod.rs` and
`rio/src/contracts/index.ts` by `scripts/codegen/generate-enums.js`, stamps the WebSocket handshake
and tool envelopes, while `STREAM_SCHEMA_VERSION` in `crates/kiki-api/src/stream.rs` stamps SSE
stream frames.

## Why It Exists

Kiki has several versioned surfaces: IPC handshake envelopes, HTTP unified state, stream frames,
fixtures, and package/application versions. They were introduced at different times and do not yet
share a documented ownership model for which version field governs which surface.

## Suggested Cleanup Direction

Define version ownership for IPC handshakes, unified state, stream frames, and fixtures. Replace
hard-coded fallback/example values with generated constants where possible, and document any
protocol-specific constants that intentionally differ.

## Cleanup Trigger

When changing contract generation, unified-state publication, Rio fallback state, or IPC examples.

## Priority

Low

## Related Docs

- [Contracts surface](../arch/contracts.md)
- [Core-Rio IPC](../ipc/core-rio.md)
- [Release and Distribution Pipeline](../roadmap/release-and-distribution-pipeline.md)
