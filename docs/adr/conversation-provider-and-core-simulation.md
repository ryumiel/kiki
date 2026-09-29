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

Rio owns the logical conversation and the OpenAI Realtime provider session directly,
including provider authentication, wire events, response creation, recovery and
provider media transport through its adapter boundary. Rio also owns context,
supported tool mapping and correlation. Airbridge in Kiki mode is a native client
for devices, audio, PTT and presentation; it opens no provider connection and
receives no provider credentials. Core remains authoritative for cockpit state,
validation, eligibility and execution. [Rio boundaries](../arch/rio-boundary.md)
owns the topology; [Rio architecture](../../rio/architecture.md) separates the
implemented baseline from the accepted transition.

Client-to-Rio and Rio-to-provider transports are independent choices. WebSocket
and Rio-owned native WebRTC, including a supervised headless native worker, are
both legitimate provider implementations. Transport and library selection remain
open. A worker belongs to Rio's service boundary and does not become another
conversation controller. Direct access through the intended personal authentication
route is accepted as feasible; credential lifecycle still needs qualification.
[Native-client voice behavior](../specs/native-client-voice-session.md) owns the
client lifecycle and action-observation requirements.

Provider selection is explicit and fixed for a running process. Grok remains the
default; the deterministic provider is an explicitly selected test adapter.
Changing provider requires a new session/restart. Failures never switch provider,
credentials or billing route automatically. Native provider media stays inside
Rio's service boundary, while physical capture and audible playback belong to the
client. PCM is not a universal internal provider-interface requirement.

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
preparation without implying live-provider or DCS qualification. Keeping the
provider session with Rio gives context, tools and conversation policy one owner,
and lets native clients remain provider-independent. Reusing Airbridge as a
provider endpoint would distribute Kiki's conversation across two application
controllers and require extending a voice-only provider boundary with tool logic.

The service boundary leaves room for native WebRTC without coupling Kiki to the
Airbridge application. Neither transport is presumed faster or more reliable;
selection requires comparable media, tool, teardown and packaging evidence.
Existing Core control/state surfaces support the distributed deployment without
raw DCS relay or general extension extraction.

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

- Airbridge owns OpenAI credentials, WebRTC and the provider session in Kiki mode:
  abandoned because it splits conversation authority and couples clients to the
  provider; native devices and presentation remain client-owned — 2026-09-28.
- Airbridge-to-provider WebRTC with Rio sideband: rejected for Kiki mode because
  the client would still participate in provider integration — 2026-09-28.
- Require raw DCS relay or a generic extension platform before the first native
  client: rejected because Core already owns the protected state/control boundary
  needed for this deployment — 2026-09-28.

## Consequences

Provider-independent orchestration and real Core validation can be tested on
macOS without cloud credentials, Vosk, DCS or hardware. Explicit adapters expose
the unavailable boundaries rather than replacing Core with canned success.

The interface deliberately supports a bounded tool subset. It does not imply
provider feature parity, full COMMS/Jester coverage or a generic plugin system.
Provider-specific input and interruption limitations remain adapter concerns;
recovery may discard an utterance rather than risk replay or mixed input.

The deterministic native-media adapter remains an internal test double, not a
client protocol or OpenAI integration. The direct provider adapter, client admission
and playback accounting, credential owner, and bounded outcome ledger are not yet
implemented. New client contracts and any private worker protocol need separate
design and approval; this decision freezes no wire shape and changes no Core schema.

Existing Windows local speech and Grok behavior remain available. A first Mac
client does not establish Windows OpenAI support, and Windows parity is required
before changing its default. Windows/DCS, real-network and live-provider
qualification remain separate delivery gates in the
[existing roadmap](../roadmap/provider-backed-realtime-voice-path.md).

## Decision history

- 2026-09-09 — created — [PR #244](https://github.com/ryumiel/kiki/pull/244)
- 2026-09-19 — Restructured this record into the AFDS decision-record format — preserve its decision and history under the current documentation standard — [commit 6ff8113](https://github.com/ryumiel/kiki/commit/6ff8113ab8a5aad887245bf23a9cb1b573fdf136)
- 2026-09-19 — renamed from `adr-021-provider-neutral-conversations.md` — [PR #281](https://github.com/ryumiel/kiki/pull/281)
- 2026-09-28 — Assign the OpenAI provider session to Rio and native devices/presentation to the client — keep conversation authority together and frontend transport independent — provenance pending: this local change has no commit or PR yet
