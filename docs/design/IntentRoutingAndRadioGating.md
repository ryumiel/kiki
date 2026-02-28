# Design: Intent Routing and Radio Gating (Decisions)

> Status: Implemented
> Scope: durable design decisions
> Detailed implementation appendix: [IntentRoutingAndRadioGating.appendix.md](IntentRoutingAndRadioGating.appendix.md)

## Problem statement

Intent validation previously accepted many commands without resolving recipient context from active radio state, causing category and recipient mismatches.

## Decision summary

1. Core is the source of truth for active transmit context.
2. Frequency is the primary key for radio-recipient resolution.
3. Agent path and desktop PTT path use the same validation chain.
4. ICS-only intents are explicitly gated by input type and aircraft state.
5. Contract reason codes are used to report blocked execution.

## Validation model

- Resolve known intent and routing category.
- Resolve recipient either from explicit payload (agent path) or active radio frequency (desktop path).
- Check category compatibility and radio reachability.
- Apply input/source constraints (radio vs ICS) and phase/ground constraints.
- Return execute vs blocked with canonical reason code.

## Compatibility and migration

- CLI path remains bypass-oriented for debugging workflows.
- Carrier and ATC recipient overlap is handled with category-aware discrimination.
- Detailed migration notes and examples are in the appendix.

## Canonical related docs

- Comms intent specs index: [../specs/comms-intents.md](../specs/comms-intents.md)
- IPC and contracts overview: [../ipc/README.md](../ipc/README.md)
- Architecture overview: [../arch/overview.md](../arch/overview.md)

## Appendix

Full rationale, pseudocode, tables, and implementation-phase detail:

- [IntentRoutingAndRadioGating.appendix.md](IntentRoutingAndRadioGating.appendix.md)
