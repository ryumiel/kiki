# Kiki Interaction Model

> Status: active spec
> Scope: product-level interaction behavior, context use, lane selection, and VR-first rules

This document captures the intended interaction model for Kiki as a voice-first VR companion. It describes product behavior and operating constraints, not implementation ownership or runtime topology.

The context-first, two-lane, and VR rules below govern DCS interaction. They do
not impose cockpit context, a fast lane, or VR on standalone
[General voice chat](general-voice-chat.md). The accepted wider Activity/Capability
direction is owned by the
[boundary decision](../adr/activity-capability-and-client-boundaries.md), with
delivery sequencing in the [platform roadmap](../roadmap/pluggable-platform-architecture.md).

For current system architecture, see [../arch/overview.md](../arch/overview.md). For the specs bucket index, see [README.md](README.md). For concrete comm intent behavior, see [comms-intents.md](comms-intents.md).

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

## Focused Specs

The overall interaction model is complemented by narrower specs for areas that benefit from tighter ownership and clearer review.

- [radio-realism.md](radio-realism.md) defines the radio realism modes and how they affect phrasing and correction.
- [persona-boundaries.md](persona-boundaries.md) defines how persona may shape tone without changing correctness or safety.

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

- [README.md](README.md) for the specs bucket index
- [radio-realism.md](radio-realism.md) for radio realism modes
- [persona-boundaries.md](persona-boundaries.md) for persona constraints
- [../arch/overview.md](../arch/overview.md) for current system architecture and lane ownership
- [comms-intents.md](comms-intents.md) for comm intent and checklist specs
- [../ipc/core-rio.md](../ipc/core-rio.md) for Core and Rio interaction sequences
- [../../contracts/tool-request.schema.json](../../contracts/tool-request.schema.json) for tool request contracts
