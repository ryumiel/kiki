# ADR-007: Intent Routing and Radio Gating

## Context

Intent validation previously accepted many commands without resolving recipient context from active radio state. That allowed category mismatches, inconsistent agent-versus-desktop behavior, and blocked-reason drift across execution paths.

## Decision

1. Core is the source of truth for active transmit context.
2. Frequency is the primary key for radio-to-recipient resolution.
3. Agent-driven requests and desktop PTT requests use the same validation chain.
4. ICS-only intents are explicitly gated by input type and aircraft state.
5. Contract reason codes remain the canonical blocked-execution surface.

## Rationale

The shared validation chain prevents routing and blocked-reason behavior from
drifting between agent and desktop requests.

## Rejected alternatives

No rejected alternatives were recorded in the source decision; this migration
does not infer any.

## Consequences

- Validation resolves a known intent and routing category before execution.
- Recipient resolution may come from explicit payload data or the active radio frequency, but both paths converge on the same compatibility checks.
- CLI workflows remain bypass-oriented for debugging.
- Carrier and ATC overlap continues to require category-aware discrimination.
- Detailed routing behavior stays in the owning specs, architecture docs, and module-local execution notes rather than the ADR itself.

## Decision history

- 2026-03-07 — created — [commit b38dfae](https://github.com/ryumiel/kiki/commit/b38dfae)
- 2026-09-19 — Restructured this record into the AFDS decision-record format — preserve its decision and history under the current documentation standard — [commit 6ff8113](https://github.com/ryumiel/kiki/commit/6ff8113ab8a5aad887245bf23a9cb1b573fdf136)
- 2026-09-19 — renamed from `adr-007-intent-routing-radio-gating.md` — [migration commit 5b82bef](https://github.com/ryumiel/kiki/commit/5b82befc7a50c5b0e2629ac392c0fe0383843baf)

## Related

- [comms intent specs](../specs/comms-intents.md)
- [IPC overview](../ipc/README.md)
- [architecture overview](../arch/overview.md)
- [Jester/Rio deep dive](../knowledge/jester-rio.md)
