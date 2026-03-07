# ADR-007: Intent Routing and Radio Gating

**Status:** Accepted
**Date:** 2026-03-07

## Context

Intent validation previously accepted many commands without resolving recipient context from active radio state. That allowed category mismatches, inconsistent agent-versus-desktop behavior, and blocked-reason drift across execution paths.

## Decision

1. Core is the source of truth for active transmit context.
2. Frequency is the primary key for radio-to-recipient resolution.
3. Agent-driven requests and desktop PTT requests use the same validation chain.
4. ICS-only intents are explicitly gated by input type and aircraft state.
5. Contract reason codes remain the canonical blocked-execution surface.

## Consequences

- Validation resolves a known intent and routing category before execution.
- Recipient resolution may come from explicit payload data or the active radio frequency, but both paths converge on the same compatibility checks.
- CLI workflows remain bypass-oriented for debugging.
- Carrier and ATC overlap continues to require category-aware discrimination.
- Detailed rationale, pseudocode, tables, and migration notes stay in the implementation appendix rather than the ADR itself.

## Related Docs

- Comms intent specs index: [../specs/comms-intents.md](../specs/comms-intents.md)
- IPC and contracts overview: [../ipc/README.md](../ipc/README.md)
- Architecture overview: [../arch/overview.md](../arch/overview.md)
- Implementation appendix: [../knowledge/intent-routing-and-radio-gating-appendix.md](../knowledge/intent-routing-and-radio-gating-appendix.md)
- Related deep dive: [../knowledge/jester-rio.md](../knowledge/jester-rio.md)
