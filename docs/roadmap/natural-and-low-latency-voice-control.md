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

- flight phase filtering is still not encoded as a full intent-level rule set. The comms
  validation pipeline is entirely phase-unaware: no intent JSON has an `allowed_phases` field,
  the validation context does not carry `FlightPhase`, and no `PHASE_BLOCKED` reason code exists.
  The intent schema uses `additionalProperties: false`, so a schema change is required before
  any intent can be annotated. Phase filtering would be post-recognition validation only —
  grammar selection is unaffected. 222 intents across 8 files need potential annotation; tier-1
  scope is approximately 47 ground-crew and carrier intents.
- recipient unit-type discrimination still needs refinement so carrier-only intents do not resolve
  against shore ATC just because they share a broader category. Root cause: both carrier and ATC
  routing categories map to the same VAICOM wire string, so the category compatibility check
  loses the carrier-vs-ATC distinction. The fix is small: compare routing category enum values
  directly instead of going through the wire string.

## Pilot-Visible Outcomes

When this roadmap item closes:

- pilots can speak naturally without memorizing rigid command lists
- time-critical radio and system interactions remain fast enough for mission use
- impossible or unsafe requests are rejected by flight context rather than executed optimistically
- recipient resolution feels believable in mixed environments such as carrier versus shore ATC

## Technical Enablers

- complete phase-based validation rules for the relevant intent categories
- tighter recipient compatibility rules that go beyond broad category matching
- continued alignment between local PTT recognition, agent-originated requests, and the same
  Core-owned validation chain
- clear blocked-reason behavior surfaced through the existing UX feedback path

## Key Risks / Unknowns

- flight-phase rules can become too permissive or too strict without careful category-by-category
  tuning; the schema design (allow-list vs deny-list) and the phase confidence threshold both
  affect this balance
- recipient discrimination can drift if compatibility rules are split across multiple layers
  instead of staying Core-owned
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
- recipient compatibility distinguishes the cases that currently blur carrier and shore ATC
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
