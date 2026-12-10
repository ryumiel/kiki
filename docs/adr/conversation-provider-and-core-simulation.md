# ADR-021: Provider-Neutral Conversation and Explicit Core Simulation

## Context

Kiki must prepare a distributed voice path on macOS while Windows simulation and
device integrations are unavailable. Rio's orchestration previously depended on
the concrete Grok client, making a second provider inseparable from its wire and
PCM behavior. A local test path must exercise Core decisions without pretending
that mocked execution qualifies DCS or a live provider.

This decision extends the headless composition established by
[ADR-005](headless-core-composition.md). The deployed cockpit route retains
its separate media and control transports under [ADR-013](core-rio-audio-transport.md).
The v3 client route carries control and both audio directions on one connection.
Both retain the
contract authority defined by [ADR-020](contract-source-of-truth.md).

## Decision

Implement v3 in the independent Go module at `kiki-rio/` in the existing
monorepo. Its executable is `kiki-rio` (Windows: `kiki-rio.exe`). Keep the
TypeScript implementation in `rio/` on v2 while clients migrate. With separate executables, both clients can test v3 while their existing
provider paths continue to use v2. Extending v2 in place would couple those migrations.
Both implementations retain the repository's shared contract ownership.

Rio implements the Host role and owns the logical conversation and the OpenAI
Realtime provider session directly,
including provider authentication, wire events, response creation, recovery and
provider media transport through its adapter boundary. Rio also owns context,
supported tool mapping and correlation. Kiki's existing Rust/Tauri desktop is the
first native client: its Rust client layer owns devices, capture/playback, PTT
and client transport; its frontend owns presentation and session controls. In
client mode it connects to Rio without starting a local Core/runtime or a competing
Rio process. It opens no provider connection and receives no provider credentials.
Core remains authoritative for cockpit state,
validation, eligibility and execution. [Rio boundaries](../arch/rio-boundary.md)
owns the topology; [Rio boundary](../arch/rio-boundary.md) separates the
implemented baseline from the accepted transition.

Client-to-Rio and Rio-to-provider transports are independent choices, owned by
[Native-client transport](native-client-transport.md) and
[Realtime provider transport](realtime-provider-transport.md). Changing either
transport does not transfer conversation or Core authority.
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
[Core-Rio IPC](../ipc/core-rio.md) and the [Go Rio guide](../../kiki-rio/README.md).

## Rationale

Separating provider concerns from Core validation enables bounded macOS
preparation without implying live-provider or DCS qualification. Keeping the
provider session with Rio gives context, tools and conversation policy one owner,
and lets native clients remain provider-independent. Reusing Kiki's desktop keeps
client delivery and verification in this repository; an Airbridge change is not
a dependency. Airbridge remains a research reference and possible future client.
Reusing Airbridge as a provider endpoint would distribute Kiki's conversation across two application
controllers and require extending a voice-only provider boundary with tool logic.

Existing Core control/state surfaces support the distributed deployment without
raw DCS relay or general extension extraction.

## Rejected alternatives

- Replace Rio with a second Host daemon: duplicates existing conversation and
  provider ownership instead of reusing its session lifecycle.

- Keep Grok-specific calls in Rio composition: rejected because a second provider
  would duplicate orchestration, validation and lifecycle policy.
- Require PCM for every provider: rejected because native provider media inside
  Rio and physical client capture/playback need not share one internal PCM interface.
- Add dynamic provider discovery or automatic failover: rejected because it adds
  unnecessary framework and credential/billing ambiguity to a bounded deployment.
- Replace Core with canned tool success: rejected because it cannot verify real
  eligibility, freshness, dispatch or failure semantics.
- Make simulation the normal runtime default: rejected because simulated state
  must be explicit and normal Windows/device behavior must remain available.
- Airbridge owns OpenAI credentials, WebRTC and the provider session in Kiki mode:
  abandoned because it splits conversation authority and couples clients to the
  provider; native devices and presentation remain client-owned.
- Airbridge-to-provider WebRTC with Rio sideband: rejected for Kiki mode because
  the client would still participate in provider integration.
- Require Airbridge as the first client: rejected because Kiki already owns a
  Rust/Tauri desktop and can deliver its client without a second product dependency.
- Require local Core startup for a desktop voice client: rejected because the
  client must attach to Rio independently of where Core runs; preserve the
  existing local-runtime composition as a separate deployment mode.
- Require raw DCS relay or a generic extension platform before the first native
  client: rejected because Core already owns the protected state/control boundary
  needed for this deployment.

## Consequences

The [Activity/Capability boundary decision](activity-capability-and-client-boundaries.md)
extends these ownership rules to General and Radio Training without requiring
Core. The simulation composition below remains the DCS preparation path; it is
not a prerequisite for those Activities. This record continues to own provider,
client-media, and cockpit authority rather than General's selection behavior.
The [remote-client deployment decision](remote-client-deployment.md) selects the
iOS deployment roles and network boundary without redefining those authorities.

Provider-independent orchestration and real Core validation can be tested on
macOS without cloud credentials, Vosk, DCS or hardware. Explicit adapters expose
the unavailable boundaries rather than replacing Core with canned success.

The interface deliberately supports a bounded tool subset. It does not imply
provider feature parity, full COMMS/Jester coverage or a generic plugin system.
Provider-specific input and interruption limitations remain adapter concerns;
recovery may discard an utterance rather than risk replay or mixed input.

The deterministic native-media adapter remains an internal test double, not a
client protocol or OpenAI integration. Desktop client mode now has independent
bootstrap, shutdown ownership, private Rio socket transport, bounded native
capture/playback and fixture-backed presentation; local-runtime composition
remains the default. Actual gateway-to-client integration and physical device
qualification are separate evidence scopes.
The Rio native session seam now owns operation admission, playback accounting and
bounded observed outcomes. A direct OpenAI adapter uses the explicit personal
credential source and has local fake HTTP/WebSocket qualification plus a bounded
live compatibility pass for the selected route, profile and source revision in
the [historical Rio probe record](https://github.com/ryumiel/kiki/blob/13d9c8026c0ac7c19279d824a5d889c29000d86e/rio/README.md#live-openai-compatibility-probe).
That synthetic adapter exchange does not qualify other routes or profiles,
Core execution or physical playback. The Rio private gateway is implemented alongside the Rust client
transport and device/media software. The local client contract is registered.
Committed schema fixtures and profile checks validate wire behavior independently
of runtime consumers. The native worker has software fixture evidence; the
[native-client qualification record](../specs/native-client-voice-session.md#qualification-record-2026-10-05)
owns actual client-to-gateway, live-provider and physical-device observations
and their remaining limits. Core schemas remain unchanged.

Existing Windows local speech and Grok behavior remain available. A first Mac
client does not establish Windows OpenAI support, and Windows parity is required
before changing its default. Windows/DCS, real-network and broader live-provider
qualification remain separate delivery gates in the
[existing roadmap](../roadmap/provider-backed-realtime-voice-path.md).
