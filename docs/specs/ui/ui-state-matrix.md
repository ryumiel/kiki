# UI State Matrix

> Status: active spec
> Scope: important user-visible state changes and the expected desktop and VR response

This document summarizes how the UI should respond to important runtime, transport, and local state changes. It complements the surface specs by making edge cases explicit.

## Desktop State Matrix

| Surface | Trigger / state | Expected UI behavior | Notes |
| --- | --- | --- | --- |
| Global Header | Core not yet seen | show waiting status pill | distinct from explicit failure |
| Global Header | Core lost after previously being healthy | show error status pill | should not look like first-load waiting |
| Global Header | reconnecting | show reconnect banner with attempt count and retry action | actionable shell state |
| Global Status Bar | no active PTT and not listening | show idle footer state | steady-state baseline |
| Global Status Bar | listening channel active | show listening channel | lower salience than TX |
| Global Status Bar | TX active | show active TX channel | strongest footer emphasis |
| Preflight Check | no data yet | show waiting summary | do not display false failures before initial data |
| Preflight Check | all checks pass | show all systems go | positive go/no-go state |
| Preflight Check | one or more checks fail | show issue count | individual failures stay visible |
| Preflight Check | capture active and RMS is zero | flag audio level failure | distinct from capture inactive |
| Preflight Check | no PTT bindings | show failed readiness item and route to settings/PTT | actionable issue |
| Preflight Check | subsystem disconnected | show failing row with detail string | non-interactive audit-style behavior |
| Mission Feed | no active session | show idle or no active recognition text | baseline state |
| Mission Feed | PTT begin event | show transmitting state and timer | timer derived from start time |
| Mission Feed | recognition partials arriving | show latest partial text | partial text is volatile |
| Mission Feed | recognition final with null intent | show no match state | not a crash or malformed data condition |
| Mission Feed | fallback engaged | show fallback panel | reason is important user-facing context |
| Mission Feed | ambiguous recipient | show candidate list and guidance | high-value clarity state |
| Mission Feed | no messages | show empty log state | neutral empty state |
| Mission Feed | Rio disconnected | show disconnected status strip | should remain readable even with old messages present |
| Mission Feed | tool dispatched | add in-progress item in event gutter | trace ID is visible context |
| Mission Feed | tool blocked | transition item to blocked and show reason in event gutter | blocked reason is primary detail |
| Mission Feed | historical fetch fails | show inline load error | should not remove already available live events |
| Mission Feed | filters hide all entries | show no matching events state | distinct from no events ever |
| Mission Feed | user scrolls away from bottom | disable auto-scroll and show jump-to-latest affordance | preserves reading position |
| Mission Feed | conversation exchange complete | auto-group exchange with collapse affordance | traceId links pilot → kiki → tool events |
| Mission Feed | radio traffic received | show amber-bordered radio entry in conversation feed | DCS radio messages from VAICOM |
| Mission Feed | VAICOM disconnected | suppress radio filter chip or show degraded radio indicator | radio stream depends on VAICOM; do not show false empty state |
| Mission Feed | event gutter visible | show compact event log in right zone | cross-highlights with conversation on hover |
| Mission Feed | auxiliary panel open | auto-collapse event gutter | one companion column at a time |
| Auxiliary panel | panel toggled on | show split pane with panel content | resizable split |
| Auxiliary panel | panel toggled off | collapse split, restore event gutter if on Mission Feed | clean transition |
| Callability | backend unavailable | show disconnected/no data guidance | avoid implying empty capabilities is normal |
| Callability | cooldown remaining | show live countdown | cooldown should disappear at zero |
| Telemetry | Core disconnected | show disconnected placeholder | no modal action without data |
| Telemetry | copy action succeeds | show temporary copy feedback | local UI state only |
| State Viewer Modal | open with snapshot | render grouped top-level sections | should not mutate original snapshot object |
| Toast stack | transient success/info | auto-dismiss after configured duration | non-blocking feedback |
| Toast stack | warning/error | show alert semantics | may still auto-dismiss unless marked persistent |
| Error boundary | single screen fails | isolate failure to that screen where possible | preserve rest of shell |

## Configuration State Matrix

| Surface | Trigger / state | Expected UI behavior | Notes |
| --- | --- | --- | --- |
| General Settings | loading | show loading panel | do not show partial editable table before config arrives |
| General Settings | save failure | show visible error feedback | preserve edited intent where practical |
| Audio settings | capture running | show live RMS bar and active device | live health state overlays settings state |
| Audio settings | sample playback fails | show inline sample error | useful during device validation |
| PTT bindings | listening for capture | show prominent listening banner | capture mode should be unmistakable |
| PTT bindings | active TX slot | emphasize active row | supports live validation |
| VR settings | loading | show VR settings loading state | prevent partial editor behavior |
| VR settings | live preview on | keep preview state obvious | preview is a mode, not hidden background behavior |
| VR settings | conflicting zone usage | warn in zone editor | helps avoid unreadable HUD layouts |
| VR settings | active built-in profile | visually identify active profile | distinct from custom layout |

## VR State Matrix

| Surface | Trigger / state | Expected UI behavior | Notes |
| --- | --- | --- | --- |
| Subtitle | normal informational event | show transient caption | short-lived confirmation |
| Subtitle | warning severity | increase visual salience | warnings should remain readable during high workload |
| Comms card | executed | show success-state card | short-medium persistence |
| Comms card | blocked | show blocked-state card and reason | reason is key to recovery |
| Checklist | active | show current and next step | persistent guidance |
| Checklist | completed | show completed styling | should remain semantically obvious |
| Overlay runtime | DND phase active | suppress non-warning overlays and/or queue them | exact replay policy belongs to runtime, suppression is user-visible |
| Overlay runtime | critical/warning event during DND | allow critical item through | safety/usability rule |
| Overlay runtime | widget stack exceeds max | apply stack cap behavior | prevent HUD overload |
| VR preview | desktop preview consumer active | reflect same logical layout semantics as live VR | consumer differs, UI logic should not |

## Recommended Fixture States

When building mocks, screenshots, or tests, cover at least these states:

1. healthy steady state
2. first-load waiting state
3. subsystem disconnected state
4. reconnecting state
5. recognition no-match state
6. ambiguous recipient state
7. blocked action state
8. audio no-signal state
9. Mission Feed historical load error state
10. VR DND suppression state
11. VR warning override state
12. binding capture/listening state
13. Mission Feed with threaded conversation exchange
14. Mission Feed with radio traffic entries
15. Mission Feed with event gutter + auxiliary panel transition
16. Auxiliary panel open alongside primary view

## Canonical References

- `desktop-ui.md`
- `vr-ui.md`
- `ui-data-models.md`
- `../../arch/ui-observability.md`
- `../../arch/vr-system.md`
