# API Control-Catalog Coupling

## Affected Modules

- `crates/kiki-api/`
- `crates/kiki-dcs/`
- `crates/kiki-core/`

## Impact

The HTTP/SSE API layer depends on adapter-owned catalog types for delta subscriptions. Changes
to DCS loader types propagate into the API layer, and its production dependency prevents closing
the plugin RFC's decoupling prerequisite.

## Why It Exists

The earlier WorldModel cleanup removed production adapter imports and its debt record was deleted
in [the cleanup commit](https://github.com/ryumiel/kiki/commit/f746bc7140720116f9e869727a8ad122e4db7e7e).
[PR #179](https://github.com/ryumiel/kiki/pull/179) subsequently restored working catalog-backed
subscriptions by promoting `kiki-dcs` from a test dependency to a production dependency.

The current boundary is visible in the [API manifest](../../crates/kiki-api/Cargo.toml),
[stream construction](../../crates/kiki-api/src/stream.rs), and
[subscription manager](../../crates/kiki-api/src/subscriptions.rs). Stream subscriptions consume
DCS loader control/output definitions directly. This is a catalog-boundary gap, not a recurrence
of the removed WorldModel imports.

## Suggested Cleanup Direction

Introduce a domain-owned catalog boundary; a control-catalog trait in `kiki-core` is the proposed
direction. Validate the interface against current callers before adopting it. Preserve working
catalog loading, ID validation, and value extraction while removing the API's production adapter
dependency. Do not return to the empty catalog that PR #179 repaired.

## Cleanup Trigger

Before closing the plugin architecture's Phase 0 gate or beginning Phase 1.

## Priority

Medium

## Related Docs

- [Implementation follow-up #271](https://github.com/ryumiel/kiki/issues/271)
- [Plugin architecture RFC](../arch/plugin-architecture-rfc.md)
- [Catalog and subscriptions](../arch/dcs-bios-catalog-and-subscriptions.md)
