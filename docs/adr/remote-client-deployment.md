# Remote Client Deployment

## Context

The iOS client needs access to the qualified Host voice experience without
moving conversation or domain execution onto the phone. Client networking and
remote DCS execution have different deployment needs and can evolve independently
of Activity authorization.

## Decision

The iOS application is a client only. It connects to Rio on the Host and does
not host Rio, provider credentials, or capability execution. The
[provider decision](conversation-provider-and-core-simulation.md) remains the
owner of conversation, provider, and physical-media authority; this record
selects the remote deployment roles under that boundary.

Client-to-Host transport and remote capability transport are separate design
and trust boundaries. The first iOS delivery supports a user-managed LAN.
Users arrange wider access through their own VPN or Tailscale connection; Kiki
does not manage or qualify those tools. Public-network hardening is not part
of this delivery. Actual access assumptions and minimal connection behavior
must be specified accurately, without claiming that LAN membership proves
peer identity or protects traffic.

Reuse the existing native-client v2 application protocol for the network path:
message schema, codecs, shared fixtures, and session lifecycle remain the
starting point. Host and client use one supported application protocol version. Mismatched peers
are rejected before operation admission with update guidance; no backward
compatibility, negotiation, or fallback decoder is required. The [native-client contract](../ipc/native-client.md) retains message authority.
Use a TCP byte-stream adapter with unchanged v2 NDJSON and the existing gateway
and session. Select one listener per Rio process, preserving single-owner
admission. Default network binding is loopback; a specific trusted LAN address
requires explicit opt-in. TCP has no authentication or encryption: destination
configuration and version checks do not authenticate the Host, and Unix
filesystem trust does not apply. The [remote IPC guide](../ipc/remote-client.md)
owns binding and access procedure without duplicating message authority.

The remote protocol is developed first on one Mac, with Rio and a separate
client process using the intended remote transport over loopback. The gateway
feeds the existing Rio session engine. This is the same remote contract that
iOS will consume, not a second temporary protocol or network exposure of the
private native socket. Physical Host/iOS qualification remains the final gate.

The Mac adapter, gateway, client, binding metadata and tests are delivered
coherently against the shared message shapes and bounds. Network metadata
references the shared profile; Unix endpoint rules remain local. Any later
wire change must update the shared authority and affected consumers together.
Existing repository approval rules still apply.

The iOS client reuses the existing Tauri React/Ionic presentation and Rust
worker in `kiki-desktop`. Its mobile library entry initializes client commands
only; desktop runtime, tray, provider and Core services are excluded by target
dependencies. The minimum deployment target is iOS 26.0. Native AVAudioSession,
AVAudioEngine and AVAudioConverter media cross a synchronous bounded C ABI;
Swift owns native memory and Rust retains wire/session identity authority.
The selected Xcode Swift compiler builds the bridge without a plugin dependency.
Foreground loss retires media immediately; explicit Connect/Recover is required
to establish fresh idle readiness.

Admitted iOS media uses one lazy shared AVAudioEngine with Voice Processing
under the VoiceChat session mode. Connect does not start an engine or collect
input. Output-only use keeps native VP input muted with no app tap; acknowledged
PTT alone admits a tap and unmute. After first admitted media, one warmed graph
remains native-muted and tap-free between turns until End/retirement stops it.
Mute is not hardware-off. Native capability
failure stops media without a fallback; Simulator logic coverage does not qualify
physical DSP or audibility. The remote guide owns the precise lifecycle and
observed capability limits.

The normal client also exposes passive local audio metadata through a Rust-owned
UI DTO and change events. Observation has no media or network authority and
creates no session activation, graph or tap. Missing, paused and retired values
remain explicit rather than becoming false hardware claims. Rio wire contracts
are unchanged; the remote guide owns observation caveats.

## Rationale

Keeping iOS client-only reuses the qualified Host experience and avoids
distributing provider credentials or domain execution. Separating the two
network boundaries lets iOS proceed without a remote DCS runtime. A LAN scope
and one supported protocol version limit the initial deployment and maintenance
burden to the concrete paired-client use case. TCP reuses the existing byte-stream
codecs, bounded writer and Rust worker without introducing another framing layer.

A single-Mac first implementation isolates protocol and lifecycle failures from
iOS device integration while preserving the intended process boundary. iOS
foreground and interruption requirements still inform the evolving contract.
Exercising real peers while defining exchanges exposes unnecessary protocol
features and missing lifecycle behavior early.

## Rejected alternatives

- Add WebSocket framing for the first client hop: TCP already fits the existing
  stream gateway and worker; no first-delivery requirement justifies another adapter.
- Define a second remote application protocol by default: duplicates existing
  codecs, lifecycle behavior, and fixtures without a demonstrated need.

- Complete and land a standalone protocol design before Mac implementation:
  delays feedback from working peers without improving the bounded first outcome.

- Require an iOS implementation before exercising the remote protocol: couples
  wire and lifecycle debugging to device integration unnecessarily.
- Treat loopback success as remote delivery: it cannot establish physical iOS
  audio behavior or real LAN recovery.
- Put provider or capability execution on iOS: distributes credentials and
  authority instead of reusing the Host experience.
- Require remote DCS transport before iOS: couples independent deployment needs.
- Provide public internet exposure or managed VPN access: expands the bounded
  LAN delivery into a networking service.
- Negotiate with old remote peers: adds compatibility machinery where both
  peers can update together.

## Consequences

The Mac TCP adapter is implemented with deterministic conformance and scoped
real-device loopback voice evidence in the
[remote guide](../ipc/remote-client.md#verification-and-qualification). The iOS
26+ client implementation reuses that worker and protocol; physical
LAN/permission/interruption/foreground qualification remains pending.
The [remote-client spec](../specs/remote-client-voice-session.md) owns
behavior and physical qualification, including a Host-owned drill and explicit
fresh-drill recovery. The [Activity/Capability decision](activity-capability-and-client-boundaries.md)
owns domain authorization and training truth; network connectivity grants no
additional authority.

The [Rio boundary](../arch/rio-boundary.md) owns intended topology; the
[platform roadmap](../roadmap/pluggable-platform-architecture.md) owns sequencing.
Local socket transport remains independently owned by
[native-client transport](native-client-transport.md).
