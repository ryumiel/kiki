# Telemetry Completeness and Source Quality Roadmap

> **Status:** Planned
> **Affected areas:** `crates/kiki-api/`, `crates/kiki-dcs/`, `crates/kiki-runtime/`, `contracts/`, `scripts/dcs/`

## Goal

Expand the world-model baseline beyond the current telemetry coverage so slow systems and other
still-missing fields become reliable inputs for voice, rules, and UX.

## Why This Is A Roadmap Item

This work spans ingest, source reconciliation, world-model semantics, Lua export coverage,
contracts, and downstream rule consumers. The multi-source architecture is already in place, but
the remaining telemetry gaps still limit what Kiki can safely infer or surface.

## Current Status

The source-quality baseline is already implemented:

- Kiki uses an accepted three-source model across KikiExport, DCS-BIOS, and VAICOM
- Core already owns source reconciliation, freshness handling, and normalization policy
- `ContextSnapshotV2` and the current world-model publication boundary are in place
- Group A telemetry coverage is already complete

What remains open:

- **Group A publication gap (resolved):** fuel quantities and fuel warnings flow through the V2
  snapshot to the published API. KikiExport supplies `fuel_internal_kg` and `fuel_external_kg` in
  the `lua` section of the unified state (`contracts/unified-state.schema.json`), and the fuel
  warning lights (`PLT_WARN_BINGO`, `PLT_WARN_LFUELLOW`, `PLT_WARN_RFUELLOW`) are published as
  DCS-BIOS control values in the `bios` section.
- the DCS-BIOS catalog has 1,041 controls; 53 are in the verified required set today. Five
  `PLT_WARN_*` controls are already mapped and published (`PLT_WARN_BINGO`, `PLT_WARN_LGEN`,
  `PLT_WARN_RGEN`, `PLT_WARN_LFUELLOW`, `PLT_WARN_RFUELLOW`). Approximately 40 additional
  warning controls remain unmapped — these cover engine fire, oil, hydraulic, oxygen, and canopy
  warnings, many of which are safety-critical.
- several Group A fields are mapped but consumed only by CLI diagnostic tooling: `hyd_press_comb`,
  `afcs_pitch`, and `master_caution` are ingested and visible in `kiki-tools` display output but
  referenced by zero rules, prompts, or voice/AI surfaces.
- Group B slow systems such as electrical, hydraulics, caution lights, and related gaps still
  need reliable source coverage. Group B needs a concrete field manifest with tiers before work
  begins. Suggested breakdown: Tier 1 — approximately 10 safety-critical warnings (engine fire,
  oil, fuel pressure, hydraulic, oxygen); Tier 2 — approximately 15 flight-control warnings;
  Tier 3 — advisory lights and environment controls.
- each new field should have a confirmed consumption path (rule, prompt, or UX surface) before
  being added to the mapping, to avoid growing the set of mapped-but-unused fields.
- some fields still need validation on source priority, availability, or operational reliability
  before they should become trusted inputs for higher-level features

## Pilot-Visible Outcomes

When this roadmap item closes:

- Kiki can reason more reliably about aircraft state instead of only the currently covered subset
- voice, rules, and UX surfaces can use a richer and more trustworthy system-state baseline
- missing or low-quality telemetry stops being a hidden limit on future roadmap items

## Technical Enablers

- Group B telemetry acquisition and mapping through the existing multi-source ingest architecture
- continued source-selection discipline so field ownership stays semantic rather than ad hoc
- world-model and contract updates where new telemetry becomes part of published state
- validation of field availability, fallback behavior, and quality before new inputs become
  authoritative

## Key Risks / Unknowns

- some desired fields may remain unavailable, unreliable, or gated by source limitations
- adding fields without clear source semantics can reintroduce reconciliation drift
- multiplayer safety and source permissions may constrain what should be considered durable
  baseline coverage

## Dependencies

- [../adr/adr-008-dcs-source-selection.md](../adr/adr-008-dcs-source-selection.md)
- [../arch/dcs-data-source-implementation.md](../arch/dcs-data-source-implementation.md)
- [../arch/unified-dcs-data-plane.md](../arch/unified-dcs-data-plane.md)
- [../arch/vaicom-comms-model.md](../arch/vaicom-comms-model.md)
- [../../contracts/unified-state.schema.json](../../contracts/unified-state.schema.json)
- [../adr/adr-015-gauge-denormalization-tuning.md](../adr/adr-015-gauge-denormalization-tuning.md) —
  gauge calibration tooling improves source quality for expanded telemetry

## Exit Criteria

- the intended Group B telemetry coverage is implemented or explicitly ruled out with durable
  source-selection guidance
- newly covered fields have clear ownership, fallback, and publication semantics
- owning docs and contracts are updated so downstream consumers can rely on the expanded state
- this roadmap item no longer carries implementation detail better owned by architecture or module
  docs

## Non-Goals

- replacing the accepted three-source model with a single-source worldview
- storing a field-by-field execution checklist in roadmap form
- using this file as the long-term home for detailed source-investigation notes

## Closeout Rule

When this roadmap item completes, move durable conclusions into
[../arch/dcs-data-source-implementation.md](../arch/dcs-data-source-implementation.md),
[../arch/unified-dcs-data-plane.md](../arch/unified-dcs-data-plane.md),
[../adr/adr-008-dcs-source-selection.md](../adr/adr-008-dcs-source-selection.md),
the relevant module docs, and any updated contracts, then delete or reduce this file so it only
reflects any still-open telemetry follow-up work.
