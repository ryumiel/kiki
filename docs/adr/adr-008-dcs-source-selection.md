# ADR-008: DCS Source Selection

**Status:** Accepted
**Date:** 2026-03-07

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

## Consequences

- Implementation tracks mixed-source ownership by field type instead of forcing a single-source worldview.
- Investigation findings remain available as a supporting appendix and implementation design input.
- Multi-aircraft extension can stay source-agnostic by keeping reconciliation semantics in Core while individual aircraft profiles carry field mappings and calibration data.

## Multi-Aircraft Architecture Concept

The multi-aircraft extension path remains source-agnostic: each aircraft profile keeps field mappings and calibration data, while Core reconciliation semantics stay consistent.

## Related Docs

- Supporting appendix: [../knowledge/dcs-data-source-investigation-appendix.md](../knowledge/dcs-data-source-investigation-appendix.md)
- Implementation design: [../knowledge/dcs-data-source-implementation.md](../knowledge/dcs-data-source-implementation.md)
- Unified data plane architecture: [../arch/unified-dcs-data-plane.md](../arch/unified-dcs-data-plane.md)
- System architecture overview: [../arch/overview.md](../arch/overview.md)
