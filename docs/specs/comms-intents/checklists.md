# Checklists

> Status: active
> Scope: checklist references and behavior boundaries

## Canonical checklist source

- Authoritative checklist definitions: [../../../contracts/checklists.json](../../../contracts/checklists.json)
- Checklist schema: [../../../contracts/checklists.schema.json](../../../contracts/checklists.schema.json)
- Pilot action schema: [../../../contracts/checklist-action.schema.json](../../../contracts/checklist-action.schema.json)

## Usage notes

- Checklist state progression and execution behavior should be validated against runtime behavior, not prose snapshots.
- Narrative examples in docs are informative only.

## Behavioral boundaries

- Runtime checklist lifecycle is expected to move through `Inactive`, `Active`, `Completed`, or `Aborted` states.
- A pilot may explicitly start, advance, or abort a named checklist. Start begins at its first step; an active checklist is not replaced, and terminal checklists may be started again.
- Telemetry-assisted steps may auto-verify only when runtime telemetry can confirm the required state. The current bounded predicate is `CHK.LANDING`'s `Gear — DOWN`: all three received, current, usable gear lamps must be boolean `true`. When the existing DCS connectivity window has expired, prior received-byte receipts expire before resumed telemetry is parsed; this preserves the cockpit memory snapshot but requires complete post-reconnection lamp frames for verification. A complete indication containing `false` holds the card and produces corrective feedback. Missing, stale, partial, or non-boolean evidence permits explicit pilot advancement and never auto-completes a step.
- Telemetry mismatches should hold the current checklist step and surface corrective feedback rather than silently advancing.
- Phase-based checklist suggestions are implementation heuristics and do not redefine the canonical checklist content in [../../../contracts/checklists.json](../../../contracts/checklists.json).
- Runtime reconciles phase from evaluated telemetry and accepted pilot actions. An active run observed in Approach owns that episode; an active non-Approach observation preserves progress and records departure. A terminal run may be retired during a later non-Approach evaluation, or during Approach reconciliation after a recorded departure. Cleanup itself does not admit a run; automatic admission still requires an eligible Approach suggestion. Rejected requests do not alter episode state, and confidence never advances a checklist.
