# DCS Data Source Decisions

> Status: Implemented
> Scope: durable source-selection decisions
> Detailed investigation appendix: [DcsDataSourceInvestigation.appendix.md](DcsDataSourceInvestigation.appendix.md)

## Decision summary

1. Keep a three-source model:
   - JarvisExport for actual physics/inventory.
   - DCS-BIOS for indicated cockpit and discrete system state.
   - VAICOM for comms world model.
2. Source selection is semantic first, not source-loyalty first.
3. Core owns reconciliation, freshness, and normalization policy.
4. Multiplayer safety rules are explicit and field-aware.

## Outcome

- The implementation tracks mixed-source ownership by field type.
- Investigation findings are carried into implementation docs and runtime behavior.

## Multi-Aircraft Architecture Concept

The multi-aircraft extension path remains source-agnostic: each aircraft profile keeps field mappings and calibration data, while Core reconciliation semantics stay consistent.

See detailed matrix and recommendation tables in:

- [DcsDataSourceInvestigation.appendix.md](DcsDataSourceInvestigation.appendix.md)

## Canonical related docs

- Implementation design: [DcsDataSourceImplementation.md](DcsDataSourceImplementation.md)
- Unified data plane design: [UnifiedDcsDataPlane.md](UnifiedDcsDataPlane.md)
- System architecture overview: [../arch/overview.md](../arch/overview.md)
