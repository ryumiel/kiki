# Focused UI Events Lack Ordering Tokens

## Affected Modules

- `crates/kiki-runtime`
- `crates/kiki-desktop`
- `desktop/src/stores/`

## Impact

The desktop lifecycle store can prevent domain events from mutating visible UI
state while Core is disconnected or hydrating, but focused event payloads do not
carry a revision or sequence token. During reconnect hydration, a buffered
domain event can be applied after the staged snapshot even if the event was
sampled before that snapshot. The next focused event or hydration cycle corrects
the state, but the frontend cannot prove freshness ordering for connectivity,
process, comms, flight-context, PTT, or audio health payloads.

## Why It Exists

The current focused Tauri events were introduced without changing the generated
payload contracts. The desktop store split intentionally avoided backend schema
or event payload expansion and uses frontend generation checks only to prevent
stale async lifecycle transitions.

## Suggested Cleanup Direction

Add an ordering field shared by focused snapshot commands and matching focused
events, such as a world revision, source-specific revision, or monotonic event
sequence. Then gate buffered event application against the staged hydration
snapshot, or re-read focused snapshots after reconnect before marking the
domain stores current.

## Cleanup Trigger

Address this when focused events become the primary state transport for
pilot-facing views, when a UI regression shows stale focused data after
reconnect, or when changing the focused event payload contracts for another
reason.

## Priority

Low

## Related Docs

- [UI Observability and Pilot Feedback](../arch/ui-observability.md)
- [ADR-020: Contract Source of Truth](../adr/adr-020-contract-source-of-truth.md)
