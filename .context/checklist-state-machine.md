# Checklist State Machine

Jarvis manages interactive checklists through a unified state machine 
integrated with DCS telemetry.

## Lifecycle States
- **Inactive**: Default state; no widget visible.
- **Active**: Checklist running; showing current/next steps.
- **Completed**: All steps verified; widget dismissed.
- **Aborted**: User cancelled via "Abort checklist".

## Global Commands
- "Start {checklist}"
- "Next" / "Back" / "Skip" / "Repeat"
- "Hold" / "Abort checklist"

## Telemetry Gating
Steps can be verified automatically if telemetry (via DCS-BIOS) is available:
- **AutoCheck**: Step advances automatically when condition is met (e.g., `gear == down`).
- **Manual Verify**: User must say "Check" or "Next".
- **Verified Failure**: Telemetry shows incorrect config (e.g., hook UP during landing); 
  system warns and holds the step.

## Phase Detection (v0.4 Heuristics)
Checklists are often suggested based on mission phase:
- **Startup**: `wow == true` && `rpm == 0`.
- **Approach**: `wow == false` && (`gear == down` || `flaps != up`).
- **Refuel**: Tanker intent executed + stable airspeed.

## Failure Modes
- **State Desync**: User manually toggles a switch but the checklist is on a different step.
- **Telemtry Lag**: DCS-BIOS update rate vs voice prompt timing.

## Pointers
- Specs: [docs/specs/comms-intents.md](../docs/specs/comms-intents.md)
- Logic: `core/src/checklist/`
- Telemetry: `core/src/dcs_bios/`
