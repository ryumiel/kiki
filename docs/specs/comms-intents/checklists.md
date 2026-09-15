# Checklists

> Status: active
> Scope: checklist references and behavior boundaries

## Canonical checklist source

- Authoritative checklist definitions: [../../../contracts/checklists.json](../../../contracts/checklists.json)
- Checklist schema: [../../../contracts/checklists.schema.json](../../../contracts/checklists.schema.json)

## Usage notes

- Checklist state progression and execution behavior should be validated against runtime behavior, not prose snapshots.
- Narrative examples in docs are informative only.

## Behavioral boundaries

- Runtime checklist lifecycle is expected to move through `Inactive`, `Active`, `Completed`, or `Aborted` states.
- Telemetry-assisted steps may auto-verify only when runtime telemetry can confirm the required state; missing or ambiguous telemetry should fall back to explicit pilot progression (step-specific verification and explicit pilot progression are not implemented; see [the progression gap](../../tech-debt/checklist-step-verification-gap.md)).
- Telemetry mismatches should hold the current checklist step and surface corrective feedback rather than silently advancing.
- Phase-based checklist suggestions are implementation heuristics and do not redefine the canonical checklist content in [../../../contracts/checklists.json](../../../contracts/checklists.json).
