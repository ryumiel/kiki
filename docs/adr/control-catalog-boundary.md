# Control Catalog Boundary

## Context

The API needs cockpit metadata derived from loaded DCS-BIOS definitions.
Keeping those definitions in `kiki-api` coupled the HTTP/SSE layer to DCS
loader types. The catalog boundary survives the retirement of per-control
streaming because the [catalog endpoint](../ipc/core-rio.md#qualified-read-only-cockpit-catalog)
still uses the projection.

## Decision

`kiki-core` owns the in-process catalog boundary. `kiki-dcs` implements it
over the already-loaded DCS-BIOS control map and owns DCS-BIOS decoding.
`kiki-api` reads immutable Core metadata without a production dependency
on `kiki-dcs`; `kiki-runtime` composes the loaded catalog
for normal operation and an empty catalog for simulation.

## Rationale

The boundary removes adapter details from API while retaining the loaded
production catalog. It also keeps DCS-BIOS
integer, boolean, and string decoding beside the JSON definitions rather than
conflating it with normalized telemetry extraction.

## Rejected alternatives

- Expose DCS-BIOS addresses and masks through Core — this would retain adapter
  decoding in API and spread DCS representation details across crates — 2026-09-19.
- Reuse generic telemetry extraction — gauge lookup-table normalization and its
  telemetry value model do not match raw control values — 2026-09-19.

## Consequences

Runtime composition must provide a catalog implementation to the stream
broadcaster. API tests can use domain fakes, while adapter tests verify decoding
against loaded definitions. The internal boundary is code-and-test owned under
the [contract source-of-truth policy](contract-source-of-truth.md);
the [catalog schema](../../contracts/cockpit-catalog.schema.json) owns the wire format.

## Related

- [DCS-BIOS cockpit catalog](../arch/dcs-bios-catalog-and-subscriptions.md)
- [Activity and Capability Authorization](activity-capability-and-client-boundaries.md)
