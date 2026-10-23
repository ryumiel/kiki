# Remote Client Deployment

## Context

A future iOS client needs access to the qualified Host voice experience without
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
Document network binding and access separately without duplicating that schema.

The remote protocol is developed first on one Mac, with Rio and a separate
client process using the intended remote transport over loopback. The gateway
feeds the existing Rio session engine. This is the same remote contract that
iOS will consume, not a second temporary protocol or network exposure of the
private native socket. Physical Host/iOS qualification remains the final gate.

Design and implement the network transport adapter together with the Mac gateway,
client, contract artifacts, and tests in one coherent delivery. A complete
standalone protocol specification is not a prerequisite. Reuse the current
message shapes and bounds unless concrete implementation or test evidence
requires a change; any such change updates the shared authority and consumers.
The current profile also contains Unix-socket-specific settings, so distinguish
shared wire/audio limits from local endpoint rules when adding network binding. Resolve transport,
access assumptions, and any architectural choices explicitly before implementing
the affected part, and keep the authoritative contract and documentation aligned
with each implemented exchange. Existing repository approval rules still apply.

## Rationale

Keeping iOS client-only reuses the qualified Host experience and avoids
distributing provider credentials or domain execution. Separating the two
network boundaries lets iOS proceed without a remote DCS runtime. A LAN scope
and one supported protocol version limit the initial deployment and maintenance
burden to the concrete paired-client use case.

A single-Mac first implementation isolates protocol and lifecycle failures from
iOS device integration while preserving the intended process boundary. iOS
foreground and interruption requirements still inform the evolving contract.
Exercising real peers while defining exchanges exposes unnecessary protocol
features and missing lifecycle behavior early.

## Rejected alternatives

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

Remote support is not implemented or qualified by this decision. Minimal setup,
foreground media behavior, access assumptions, and the network binding remain
pending. The [remote-client spec](../specs/remote-client-voice-session.md) owns
behavior and physical qualification, including a Host-owned drill and explicit
fresh-drill recovery. The [Activity/Capability decision](activity-capability-and-client-boundaries.md)
owns domain authorization and training truth; network connectivity grants no
additional authority.

The [Rio boundary](../arch/rio-boundary.md) owns intended topology; the
[platform roadmap](../roadmap/pluggable-platform-architecture.md) owns sequencing.
Local socket transport remains independently owned by
[native-client transport](native-client-transport.md).
