# ADR-021: Provider-Neutral Conversation and Explicit Core Simulation

## Context

Kiki must prepare a distributed voice path on macOS while Windows simulation and
device integrations are unavailable. Rio's orchestration previously depended on
the concrete Grok client, making a second provider inseparable from its wire and
PCM behavior. A local test path must exercise Core decisions without pretending
that mocked execution qualifies DCS or a live provider.

This decision extends the headless composition established by
[ADR-005](headless-core-composition.md), preserves the separate media/control
boundary in [ADR-013](core-rio-audio-transport.md), and retains the
contract authority defined by [ADR-020](contract-source-of-truth.md).

## Decision

Rio owns a logical conversation through a small internal provider interface.
Providers own authentication, wire events, response creation, connection recovery
and media. Rio owns context, supported tool mapping, correlation and conversation
lifecycle. Core remains authoritative for state, validation, eligibility and
execution. See [Rio boundaries](../arch/rio-boundary.md) and the
[Rio module architecture](../../rio/architecture.md) for implemented behavior.

Provider selection is explicit and fixed for a running process. Grok remains the
default; the deterministic provider is an explicitly selected test adapter.
Changing provider requires a new session/restart. Failures never switch provider,
credentials or billing route automatically. An adapter may own PCM or keep native
media outside Rio; PCM is not a universal provider requirement.

Use one shared validated tool path, with provider call identity separate from
Core trace correlation. Speech interruption does not cancel Core execution.
After an uncertain execution outcome, no automatic replay is allowed. Session
replacement discards stale delivery. Queues and recovery have explicit bounds.
Detailed lifecycle limits remain owned by the module architecture.

The macOS preparation path is an explicitly selected `kiki-runtime` simulation
composition exposed by `kiki-headless`. It supplies simulated cockpit state and
an in-memory executor while retaining real Core validation and dispatch. It
cannot fall through to DCS actuation. It starts no device services or competing
Rio supervisor. The normal runtime and Cargo default features remain unchanged;
native-free preparation opts out explicitly.

Exercise Rio and Core in separate authenticated loopback processes using existing
control/state contracts. Media and provider credentials stay outside that control
path. Deployment protection and qualification limits are owned by
[Core-Rio IPC](../ipc/core-rio.md) and the [runbook](../../rio/README.md).

## Rationale

Separating provider concerns from Core validation enables bounded macOS
preparation without implying live-provider or DCS qualification.

## Rejected alternatives

- Keep Grok-specific calls in Rio composition: rejected because a second provider
  would duplicate orchestration, validation and lifecycle policy — 2026-09-08.
- Require PCM for every provider: rejected because native WebRTC endpoints can
  own their media without relaying it through Rio — 2026-09-08.
- Add dynamic provider discovery or automatic failover: rejected because it adds
  unnecessary framework and credential/billing ambiguity to a bounded deployment — 2026-09-08.
- Replace Core with canned tool success: rejected because it cannot verify real
  eligibility, freshness, dispatch or failure semantics — 2026-09-08.
- Make simulation the normal runtime default: rejected because simulated state
  must be explicit and normal Windows/device behavior must remain available — 2026-09-08.

## Consequences

Provider-independent orchestration and real Core validation can be tested on
macOS without cloud credentials, Vosk, DCS or hardware. Explicit adapters expose
the unavailable boundaries rather than replacing Core with canned success.

The interface deliberately supports a bounded tool subset. It does not imply
provider feature parity, full COMMS/Jester coverage or a generic plugin system.
Provider-specific input and interruption limitations remain adapter concerns;
recovery may discard an utterance rather than risk replay or mixed input.

The deterministic native-media adapter tests the Kiki-facing boundary only.
Actual Airbridge integration still needs an agreed tool-capable transport, with
native audio, OpenAI credentials and WebRTC session ownership in Airbridge.
Windows/DCS, LAN/firewall, real-network and live-provider qualification remain
separate milestones.

## Decision history

- 2026-09-09 — created — [PR #244](https://github.com/ryumiel/kiki/pull/244)
- 2026-09-19 — Restructured this record into the AFDS decision-record format — preserve its decision and history under the current documentation standard — [commit 6ff8113](https://github.com/ryumiel/kiki/commit/6ff8113ab8a5aad887245bf23a9cb1b573fdf136)
- 2026-09-19 — renamed from `adr-021-provider-neutral-conversations.md` — [migration commit 5b82bef](https://github.com/ryumiel/kiki/commit/5b82befc7a50c5b0e2629ac392c0fe0383843baf)
