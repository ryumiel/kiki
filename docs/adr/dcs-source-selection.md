# ADR-008: DCS Source Selection

## Context

Kiki consumes overlapping DCS-adjacent data from KikiExport, DCS-BIOS, and VAICOM. Without a durable source-selection policy, field ownership, freshness handling, and multiplayer safety rules would drift between implementation areas.

## Decision

1. Keep a three-source model:
   - KikiExport for actual physics and inventory.
   - DCS-BIOS for indicated cockpit and discrete system state.
   - VAICOM for the comms world model.
2. Select sources by semantic intent, not by source loyalty.
3. Core owns reconciliation, freshness, and normalization policy.
4. Multiplayer safety rules stay explicit and field-aware.

## Rationale

Selecting by semantic intent keeps source ownership, freshness, and safety
rules consistent as the implementation grows.

## Rejected alternatives

No rejected alternatives were recorded in the source decision; this migration
does not infer any.

## Consequences

- Implementation tracks mixed-source ownership by field type instead of forcing a single-source worldview.
- Implementation design input stays in the owning architecture and implementation docs rather than the ADR itself.
- Multi-aircraft extension can stay source-agnostic by keeping reconciliation semantics in Core while individual aircraft profiles carry field mappings and calibration data.

### Multi-Aircraft Architecture Concept

The multi-aircraft extension path remains source-agnostic: each aircraft profile keeps field mappings and calibration data, while Core reconciliation semantics stay consistent.

## Decision history

- 2026-03-07 — created — [commit b38dfae](https://github.com/ryumiel/kiki/commit/b38dfae)
- 2026-09-19 — Restructured this record into the AFDS decision-record format — preserve its decision and history under the current documentation standard — [commit 6ff8113](https://github.com/ryumiel/kiki/commit/6ff8113ab8a5aad887245bf23a9cb1b573fdf136)
- 2026-09-19 — renamed from `adr-008-dcs-source-selection.md` — [migration commit 5b82bef](https://github.com/ryumiel/kiki/commit/5b82bef68a8e57112a27f57d03383cf21157bd66)

## Related

- [implementation design](../arch/dcs-data-source-implementation.md)
- [unified data plane architecture](../arch/unified-dcs-data-plane.md)
- [system architecture overview](../arch/overview.md)
