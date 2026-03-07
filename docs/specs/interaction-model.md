# Kiki Interaction Model

> Status: active spec
> Scope: product-level interaction behavior, tone boundaries, and realism modes

This document captures the intended interaction model for Kiki as a voice-first VR companion. It describes product behavior and operating constraints, not implementation ownership or runtime topology.

For current system architecture, see [../arch/overview.md](../arch/overview.md). For concrete comm intent behavior, see [comms-intents.md](comms-intents.md).

## Product Intent

Kiki is meant to feel like a capable companion system in VR rather than a thin voice command layer. Depending on the moment, it should be able to act like a wingmate, a RIO, a coach, or a tool router while remaining operationally trustworthy.

The core product promise is:

- use live context from the game and surrounding runtime
- respond naturally over voice
- act quickly when latency matters
- support realistic radio workflows without becoming brittle
- remain useful when the user's hands and eyes are already occupied

## Context-First Model

Kiki should prefer structured situational context over generic conversational guessing. Relevant inputs may include:

- aircraft telemetry and configuration
- cockpit and system state
- radio selection and recipient context
- mission, environment, and nearby facility context
- overlay, tool, and runtime state

This context is expected to shape both recognition and response quality. The same utterance may mean different things depending on aircraft, phase of flight, selected radio, or available recipients.

## Two-Lane Interaction Model

Kiki uses two complementary lanes.

### Fast Lane

Fast Lane exists for time-critical and high-confidence interaction.

It should favor:

- bounded local recognition
- deterministic execution
- dynamic grammar constrained by current context
- low latency and low ambiguity

Fast Lane is appropriate when the user needs the system to react quickly and predictably, especially during high workload phases.

Examples include:

- comm actions with clear recipient and intent structure
- checklist steps or tightly scoped procedural actions
- immediate local commands and automations

### Smart Lane

Smart Lane handles interaction that benefits from richer reasoning or more flexible language.

It should support:

- coaching and explanation
- phrase generation and recommendations
- checklist assistance and mission support
- non-urgent tool use
- companionship and natural dialogue

Smart Lane is appropriate when understanding matters more than hard latency bounds.

### Lane Selection

The interaction kernel should route requests according to urgency, confidence, and context availability.

As a rule:

- urgent, bounded, high-confidence actions should prefer Fast Lane
- exploratory, advisory, or conversational requests should prefer Smart Lane
- both lanes should share the same context foundation so the system stays coherent

## Radio Realism Modes

Kiki should support configurable radio realism modes so the interaction style can match the session the user wants.

### Casual

Casual mode prioritizes convenience and accessibility.

- accepts plain direct phrasing
- translates simple requests into correct actions when possible
- fits relaxed sessions and learning scenarios

Examples:

- "Request refueling."
- "Ask tower for landing."

### Standard

Standard mode balances convenience with realistic structure.

- accepts both shorthand and realistic phraseology
- encourages recipient-aware communication without requiring strict formatting
- fits everyday sim flying

Examples:

- "Tower, Colt 1-1, inbound."
- "Arco 1-1, Colt 1-1, approaching for refuel."

### Realistic

Realistic mode favors immersion-oriented phrasing.

- narrows accepted grammar more aggressively
- prefers role-aware and context-aware phraseology
- expects more complete recipient-specific structure

### Strict or Training

Strict or Training mode is intended for learning and correction.

- enforces tighter communication patterns
- can flag malformed or incomplete calls
- should be able to explain what was missing or how to say it correctly

Radio realism mode may influence:

- which grammars are active
- how much shorthand is accepted
- how generated radio calls are phrased
- how much corrective coaching is applied

## Persona Boundaries

Kiki should feel personal without compromising trust.

Persona may affect:

- tone of replies
- warmth and encouragement
- coaching style
- level of small talk
- how proactive the companion feels

Persona must not affect:

- operational correctness
- safety boundaries
- tool permissions
- critical command semantics
- whether an unsafe or invalid action is allowed

The system may sound calm, playful, warm, stern, or highly customized, but it must still behave like a reliable system.

## VR-First Interaction Rules

The interaction model should remain grounded in VR constraints.

- speech is the primary control surface
- response speed matters during active play
- interactions should minimize visual dependence
- realism should improve immersion without making the system unusable

## Current Scope

The first target is DCS World.

Initial priorities include:

- deep integration with DCS state and command surfaces
- dynamic radio grammar based on recipient and context
- low-latency local recognition for critical events
- contextual voice assistance and coaching
- modular tool interfaces for user-defined actions
- VR-friendly overlay and support features

## Related Documents

- [../arch/overview.md](../arch/overview.md) for current system architecture and lane ownership
- [comms-intents.md](comms-intents.md) for comm intent and checklist specs
- [../ipc/core-agent.md](../ipc/core-agent.md) for Core and Agent interaction sequences
- [../../contracts/tool-request.schema.json](../../contracts/tool-request.schema.json) for tool request contracts
