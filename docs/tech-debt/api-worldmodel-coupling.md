# API Layer WorldModel Coupling

## Status

Accepted debt

## Affected Modules

- `crates/kiki-api`
- `crates/kiki-dcs`

## Impact

kiki-api (the HTTP/SSE API layer) directly depends on kiki-dcs and imports internal types like F14Telemetry, TelemetryPayload, VaicomState, Recipient, and RadioEvent. The world model reconciliation logic (BIOS field mapping, VAICOM recipient reconciliation, preset loading) lives inside the API crate rather than in a dedicated domain layer. Any change to DCS protocol types ripples into the API crate, and the API layer cannot be tested or evolved independently of the DCS adapter.

## Why It Exists

The world model was initially built alongside the API server for rapid iteration. Extracting it into a dedicated crate was deferred because kiki-api was the only consumer of reconciled state at the time.

## Suggested Cleanup Direction

- Extract WorldModel reconciliation into a dedicated crate (e.g., kiki-world-model) that owns BIOS field mapping, VAICOM state reconciliation, and preset loading.
- Let kiki-api become a pure HTTP/SSE surface that consumes a reconciled WorldModel without importing DCS adapter internals.
- Update crates/kiki-api/src/world_model/bios_mapping.rs to accept a trait-based telemetry interface rather than the concrete F14Telemetry type.

## Cleanup Trigger

This debt should be addressed when a second consumer of reconciled world-model state appears (e.g., a rules engine or a separate monitoring surface), or when the API layer needs to be tested in isolation from DCS protocol types.

## Priority

Medium

## Related Docs

- [docs/arch/overview.md](../arch/overview.md)
- [docs/roadmap/README.md](../roadmap/README.md)
