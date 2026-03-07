# Design: E2E Comm Flow (Tanker Refuel Request)

> **Status:** Implemented
> **Implementation:** Full pipeline working end-to-end (Core + Agent Service)
> **Priority:** HIGH
> **Component:** Full stack (core + agent)

## Problem

Need one complete end-to-end communication flow working:
- Voice input → transcript
- Transcript → intent recognition
- Intent → slot extraction
- Slots → gating check
- Gating → tool execution OR blocked reason
- Result → overlay card + TTS response

## Target Intent: COMMS.TANKER_REQUEST_REFUEL

This is the simplest comm intent to implement end-to-end:
- Common use case (aerial refueling)
- Clear slot structure
- Straightforward gating rules

### Intent Specification (from CommsIntentSpecSheet.md)

| Field | Value |
|-------|-------|
| Intent ID | `COMMS.TANKER_REQUEST_REFUEL` |
| Recipient | Tanker (Texaco, Shell, Arco) |
| Required Slots | `recipient`, `callsign` |
| Optional Slots | `position`, `fuel_state` |

### Gold Line Template

```
{recipient}, {callsign}, {position}, request refuel, state {fuel_state}
```

Example:
```
Texaco, Sniper 3-1, 10 miles south, request refuel, state 6.5
```

### Gating Rules

| Rule | Condition | Blocked Reason |
|------|-----------|----------------|
| Intent recognized | Category exists in COMM_INTENTS | `INTENT_UNKNOWN` |
| Radio path | Recipient tuned on active radio | `RADIO_NOT_TUNED` |
| Frequency match | Recipient available on frequency | `FREQ_NO_RECIPIENT` |
| Cockpit state | Weight on Wheels (WoW) is false | `GROUND_ONLY` |
| Cooldown | 30s since last intent | `COOLDOWN_ACTIVE` |

## Data Flow

```
┌─────────────────────────────────────────────────────────────────┐
│                         E2E Flow                                 │
├─────────────────────────────────────────────────────────────────┤
│                                                                  │
│  1. Pilot speaks: "Texaco, Sniper 3-1, request refuel"          │
│                          │                                       │
│                          ▼                                       │
│  2. Agent: STT → transcript text                                 │
│                          │                                       │
│                          ▼                                       │
│  3. Agent: Intent recognition → COMMS.TANKER_REQUEST_REFUEL     │
│                          │                                       │
│                          ▼                                       │
│  4. Agent: Slot extraction                                       │
│     { recipient: "Texaco", callsign: "Sniper 3-1" }             │
│                          │                                       │
│                          ▼                                       │
│  5. Agent → Core: ToolRequest                                    │
│     { intent: "COMMS.TANKER_REQUEST_REFUEL",                    │
│       payload: { recipient: "Texaco", input: "1" } }            │
│                          │                                       │
│                          ▼                                       │
│  6. Core: Gating check (Radio-Aware Validation)                  │
│     - Intent & Category recognized? ✓                            │
│     - Recipient matches radio tuning? ✓                          │
│     - Recipient available on frequency? ✓                        │
│     - Cockpit state allows (WoW)? ✓                              │
│                          │                                       │
│                          ▼                                       │
│  7. Core: Execute DCS comm menu action                           │
│     (Send key sequence to DCS via VAICOM)                        │
│                          │                                       │
│                          ▼                                       │
│  8. Core → Agent: ToolResponse                                   │
│     { executed: true, trace_id: "..." }                         │
│                          │                                       │
│                          ▼                                       │
│  9. Core: Emit overlay card                                      │
│     { type: "comm_card", intent, user_line, gold_line, grade }  │
│                          │                                       │
│                          ▼                                       │
│  10. Agent: TTS response                                         │
│      "Tanker request sent"                                       │
│                                                                  │
└─────────────────────────────────────────────────────────────────┘
```

## Implementation Checklist

### Agent Service

- [ ] Update slot extraction for tanker intent
- [ ] Add gold line generation with template
- [ ] Wire xAI function call → tool request
- [ ] Handle tool response for TTS

### Core

- [ ] Add tanker gating rules to rule engine
- [ ] Implement DCS comm action executor (stub)
- [ ] Add cooldown tracking per intent
- [ ] Generate overlay card with grading

### Contracts

- [ ] Ensure ToolRequest payload includes correctedLine
- [ ] Add grade field to comm card overlay

## Testing Plan

### Unit Tests

1. Slot extraction: various phrasings
2. Gating: each blocked reason
3. Gold line: template substitution

### Integration Test

1. Mock DCS-BIOS data (airborne, tanker in range)
2. Send transcript via WebSocket
3. Verify tool request received
4. Verify tool response sent
5. Verify overlay card emitted

### Manual Test

1. Start DCS with F-14B near tanker
2. Start core + agent
3. Send text transcript (simulated)
4. Observe overlay card in logs

## Success Criteria

- [ ] Transcript "Texaco, Sniper 3-1, request refuel" → tool executed
- [ ] Missing slot → blocked with `WRONG_INPUT`
- [ ] Wrong phase (on ground) → blocked with `GROUND_ONLY`
- [ ] Radio mismatch → blocked with `RADIO_NOT_TUNED`
- [ ] Overlay card shows user line + gold line + grade
- [ ] Cooldown prevents spam within 30s (`COOLDOWN_ACTIVE`)
