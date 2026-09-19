# Control Catalog Boundary

## Context

DCS-BIOS subscription deltas need loaded control definitions to admit IDs and
read current values. Keeping those adapter definitions in `kiki-api` coupled
the HTTP/SSE layer to DCS loader types and left a plugin-architecture
prerequisite unresolved. The wire behavior remains owned by the
[DCS-BIOS delta schema](../../contracts/dcs-bios-delta.schema.json).

## Decision

`kiki-core` owns the in-process catalog boundary. `kiki-dcs` implements it
over the already-loaded DCS-BIOS control map and owns DCS-BIOS decoding.
`kiki-api` owns subscription lifecycle and delta JSON conversion without a
production dependency on `kiki-dcs`; `kiki-runtime` composes the loaded catalog
for normal operation and an empty catalog for simulation.

## Rationale

The boundary removes adapter details from API while retaining the loaded
production catalog and the established delta lifecycle. It also keeps DCS-BIOS
integer, boolean, and string decoding beside the JSON definitions rather than
conflating it with normalized telemetry extraction.

## Rejected alternatives

- Expose DCS-BIOS addresses and masks through Core — this would retain adapter
  decoding in API and spread DCS representation details across crates — 2026-09-19.
- Reuse generic telemetry extraction — gauge lookup-table normalization and its
  telemetry value model do not match subscription delta behavior — 2026-09-19.

## Consequences

Runtime composition must provide a catalog implementation to the stream
broadcaster. API tests can use domain fakes, while adapter tests verify decoding
against loaded definitions. The internal boundary is code-and-test owned under
the [contract source-of-truth policy](adr-020-contract-source-of-truth.md);
the existing JSON schema remains authoritative for the wire format.

## Decision history

- 2026-09-19 — created — [commit da67ef8](https://github.com/ryumiel/kiki/commit/da67ef8b372a3aeea70d2b1e560e7d74a753d04c)

## Related

- [DCS-BIOS catalog and subscriptions](../arch/dcs-bios-catalog-and-subscriptions.md)
- [Plugin architecture RFC](../arch/plugin-architecture-rfc.md)
