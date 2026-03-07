# Comms Intents Spec Set

> Status: active
> Scope: family-based navigation for comms specs

## Shared conventions

- Canonical blocked reasons: [../../../contracts/blocked-reasons.json](../../../contracts/blocked-reasons.json)
- Canonical intent data: [../../../intent_definitions/](../../../intent_definitions/)
- Canonical checklist data: [../../../contracts/checklists.json](../../../contracts/checklists.json)
- Supported phrasing styles remain `NATOPS-ish` and `DCS-practical`; individual intent families may accept both while keeping execution semantics consistent.
- Intent grading remains a 0-10 rubric, but exact weighting is intent-family-specific. Stable shared dimensions are recipient identification, command clarity, required slot coverage, supporting context such as own callsign or position, and brevity.
- Prose specs should explain when blocked-reason classes apply, but the canonical blocked-reason codes remain the contract values above.

## Intent families

- [ATC and Carrier](atc-and-carrier.md)
- [AWACS and Tanker](awacs-and-tanker.md)
- [Flight, Ground Crew, Jester, and JTAC](flight-ground-jester-jtac.md)
- [Checklists](checklists.md)

## Notes

- This split keeps the root entry path stable: [../comms-intents.md](../comms-intents.md)
- Full legacy draft remains available at [../../archive/legacy-comms-intents-full.md](../../archive/legacy-comms-intents-full.md)
- Use the legacy draft for old per-intent grading examples and historical wording, not as the active source of blocked-reason or checklist truth.
