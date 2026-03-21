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

- **Group A publication gap (fix immediately):** `fuel_lbs` from DCS-BIOS is extracted into
  `F14Telemetry` and used by `ingest.rs` only for the internal `CoreRuntime.snapshot` path that
  supports rule evaluation. The published `WorldModel` path in `bios_mapping.rs` does not map
  `fuel_lbs` at all, so `fuel.total_lbs` stays `None` in the `/v1/state` API and SSE stream. The
  same split affects `warn_bingo`, `warn_fuel_low_l`, and `warn_fuel_low_r`: `ingest.rs` places
  them in `SnapshotFuel`, while `bios_mapping.rs` currently publishes them only through
  `SnapshotWarnings`, not `SnapshotFuel`.
- the DCS-BIOS catalog has 1,041 controls; only 53 are mapped today. Approximately 45
  `PLT_WARN_*` warning controls are available but unmapped — these cover engine fire, oil,
  hydraulic, oxygen, and canopy warnings, all of which are safety-critical.
- several Group A fields are mapped but consumed by nothing: `hyd_press_comb`, `afcs_pitch`, and
  `master_caution` are ingested but referenced by zero rules, prompts, or UX surfaces.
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
