# Natural and Low-Latency Voice Control Roadmap

> **Status:** Active follow-through
> **Affected areas:** `crates/kiki-runtime/`, `crates/kiki-speech/`, `crates/kiki-core/`, `rio/`, `desktop/`

## Goal

Let pilots use natural phrasing while still getting low-latency, dependable control for
time-critical radio and system interactions.

## Why This Is A Roadmap Item

This work spans speech capture, local recognition, routing, Core validation, recipient
resolution, agent fallback, and pilot feedback. The current fast-lane baseline is already
implemented, but the remaining realism and safety gaps still affect whether voice control feels
trustworthy in real mission use.

## Current Status

The core voice-control baseline is already in place:

- the local fast lane exists and remains the default path for all PTT slots
- structured command parsing, parameterized grammar swap, dynamic radio grammar, and recipient
  resolution are implemented
- the two-lane local-versus-agent model is documented and active
- Core-owned routing and TX-slot rules are now formalized in accepted ADRs

What remains open:

- flight phase filtering now exists for the first reviewed catalog-backed rollout set
  (`COMMS.ATC_REQUEST_TAXI_TO_RUNWAY`, `COMMS.ATC_REQUEST_TAXI_FOR_TAKEOFF`,
  `COMMS.ATC_REQUEST_TAKEOFF`, `COMMS.ATC_TOWER_REQUEST_TAKEOFF`,
  `COMMS.ATC_REQUEST_LANDING`, `COMMS.BALL_CALL`, and
  `COMMS.CARRIER_CALL_BALL`). Broader category-by-category phase tuning remains
  open before the full comms catalog should be annotated.

Recently closed:

- Core-owned phase gating now lets catalog intents declare `allowed_phases`, carries
  WorldModel `FlightPhase` and confidence into validation, and returns `PHASE_BLOCKED` through
  the existing execution and capability paths. The durable behavior lives in
  [../../contracts/intents/README.md](../../contracts/intents/README.md) and
  [../ipc/core-rio.md](../ipc/core-rio.md).
- carrier-vs-shore-ATC recipient discrimination now compares typed routing categories before
  dispatch while still sharing the VAICOM `ATC` wire category where required. The durable behavior
  lives in [../../crates/kiki-core/src/intents/README.md](../../crates/kiki-core/src/intents/README.md).

## Pilot-Visible Outcomes

When this roadmap item closes:

- pilots can speak naturally without memorizing rigid command lists
- time-critical radio and system interactions remain fast enough for mission use
- impossible or unsafe requests are rejected by flight context rather than executed optimistically
- recipient resolution stays believable in mixed environments such as carrier versus shore ATC

## Technical Enablers

- complete phase-based validation rules for the relevant intent categories
- continued alignment between local PTT recognition, agent-originated requests, and the same
  Core-owned validation chain
- clear blocked-reason behavior surfaced through the existing UX feedback path

## Key Risks / Unknowns

- flight-phase rules can become too permissive or too strict without careful category-by-category
  tuning; the schema design (allow-list vs deny-list) and the phase confidence threshold both
  affect this balance
- improving realism must not weaken the current low-latency path or make successful phrases
  overly brittle

## Dependencies

- [../arch/audio-and-ptt.md](../arch/audio-and-ptt.md)
- [../adr/adr-006-channel-assignment-rules.md](../adr/adr-006-channel-assignment-rules.md)
- [../adr/adr-007-intent-routing-radio-gating.md](../adr/adr-007-intent-routing-radio-gating.md)
- [../../crates/kiki-speech/vosk-intent-recognizer.md](../../crates/kiki-speech/vosk-intent-recognizer.md)
- [../specs/comms-intents.md](../specs/comms-intents.md)

## Exit Criteria

- phase-based intent gating is encoded for the intended comms and system interaction categories
- the same validation model governs desktop/PTT and agent-driven requests
- owning docs are updated so this roadmap item no longer carries durable implementation detail

## Non-Goals

- replacing the current local fast lane with a cloud-only path
- restating the full speech or routing implementation in roadmap form
- turning this file into a task tracker for parser tweaks or phrase-by-phrase fixes

## Closeout Rule

When this roadmap item completes, move any new durable behavior into
[../arch/audio-and-ptt.md](../arch/audio-and-ptt.md),
[../adr/adr-006-channel-assignment-rules.md](../adr/adr-006-channel-assignment-rules.md),
[../adr/adr-007-intent-routing-radio-gating.md](../adr/adr-007-intent-routing-radio-gating.md),
and the relevant specs or module docs, then delete or reduce this file so it only reflects any
still-open follow-up work.
