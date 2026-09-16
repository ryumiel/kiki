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
from the appropriate wire version owner. Representative sources include the generated
[`CONTRACT_VERSION`](../../rio/src/contracts/index.ts) for handshake and tool envelopes,
[`STREAM_SCHEMA_VERSION`](../../crates/kiki-api/src/stream.rs) for SSE frames, and
[`DELTA_SCHEMA_VERSION`](../../crates/kiki-api/src/subscriptions.rs) for nested delta payloads.
The stream implementation also carries an independent delta fallback literal. Outer-frame and
nested-payload versions may intentionally differ; matching values do not establish shared ownership.

## Why It Exists

Kiki has several versioned surfaces: IPC handshake envelopes, HTTP unified state, stream frames,
fixtures, and package/application versions. They were introduced at different times and do not yet
share a documented ownership model for which version field governs which surface.

## Suggested Cleanup Direction

Define version ownership for IPC handshakes, unified state, stream frames, nested delta payloads, and fixtures. Replace
hard-coded fallback/example values with generated constants where possible, and document any
protocol-specific constants that intentionally differ.

## Cleanup Trigger

When changing contract generation, unified-state publication, Rio fallback state, or IPC examples.

## Priority

Low

## Related Docs

- [Implementation follow-up](https://github.com/ryumiel/kiki/issues/269)

- [Contracts surface](../arch/contracts.md)
- [Core-Rio IPC](../ipc/core-rio.md)
- [Release and Distribution Pipeline](../roadmap/release-and-distribution-pipeline.md)
