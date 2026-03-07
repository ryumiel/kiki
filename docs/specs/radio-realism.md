# Radio Realism Modes

> Status: active spec
> Scope: radio interaction style, accepted phrasing, and corrective strictness

This document defines the intended radio realism modes for Kiki. These modes tune how strict the system should be about phraseology and how much corrective coaching it should apply.

For the broader interaction model, see [interaction-model.md](interaction-model.md). For concrete comm intent behavior, see [comms-intents.md](comms-intents.md).

## Purpose

Radio realism modes let the user choose how closely the voice interaction should mirror realistic radio communication.

The mode should influence recognition, generated phrasing, and coaching behavior without changing the underlying operational intent.

## Casual

Casual mode prioritizes convenience and accessibility.

- accepts plain direct phrasing
- translates simple requests into correct actions when possible
- fits relaxed sessions and learning scenarios

Examples:

- "Request refueling."
- "Ask tower for landing."

## Standard

Standard mode balances convenience with realistic structure.

- accepts both shorthand and realistic phraseology
- encourages recipient-aware communication without requiring strict formatting
- fits everyday sim flying

Examples:

- "Tower, Colt 1-1, inbound."
- "Arco 1-1, Colt 1-1, approaching for refuel."

## Realistic

Realistic mode favors immersion-oriented phrasing.

- narrows accepted grammar more aggressively
- prefers role-aware and context-aware phraseology
- expects more complete recipient-specific structure

## Strict or Training

Strict or Training mode is intended for learning and correction.

- enforces tighter communication patterns
- can flag malformed or incomplete calls
- should explain what was missing or how to say it correctly

## Expected Effects

Radio realism mode may influence:

- which grammars are active
- how much shorthand is accepted
- how generated radio calls are phrased
- how much corrective coaching is applied

## Non-Goals

Radio realism mode should not:

- change the underlying intent semantics
- bypass safety or validity checks
- grant permissions that are otherwise unavailable

## Related Documents

- [interaction-model.md](interaction-model.md) for the overall interaction model
- [comms-intents.md](comms-intents.md) for comm behavior entry points
- [../arch/overview.md](../arch/overview.md) for current system architecture
