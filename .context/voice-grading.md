# Voice Grading & Intent Rubrics

Voice recognition for comm intents is graded on a 0–10 scale based on 
adherence to NATOPS or DCS-practical standards.

## Styles
- **NATOPS-ish**: Formal, complete phrasing (e.g., "Texaco, Sniper 3, ready precontact").
- **DCS-practical**: Optimized brevity (e.g., "Ready precontact").

## Slot Types
- **Required**: Must be present or inferable (e.g., `recipient`, `intent`).
- **Recommended**: Improves realism; missing reduces grade (e.g., `own_callsign`).
- **Optional**: Minor scoring impact (e.g., `fuel_state`).

## Standard Grading Rubric (Typical)
- **3-4 pts**: Correct recipient identified/inferred.
- **3-4 pts**: Clear intent/command keyword.
- **2 pts**: Own callsign included.
- **1-2 pts**: Brevity and lack of "fluff".

## Blocked Reasons
Executions are blocked if prerequisites fail:
- `RADIO_NOT_SELECTED`: Correct radio not keyed.
- `FREQ_MISMATCH`: Radio not tuned to recipient frequency.
- `LOW_CONFIDENCE`: Intent confidence below `threshold_execute`.
- `KILL_SWITCH_ENABLED`: Automation globally disabled.

## Failure Modes
- **Ambiguous Recipient**: Multiple tankers or ATCs available.
- **OOM Errors**: Large mission briefing (Chunk 3) overflow.
- **Type Mismatches**: Deserialization fails due to VAICOM's string/number inconsistency.

## Pointers
- Specs: [docs/specs/comms-intents.md](../docs/specs/comms-intents.md)
- Implementation: `core/src/vaicom/intents.rs`
- Contracts: [shared/contracts/](../shared/contracts/)
