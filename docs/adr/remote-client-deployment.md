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

Use the [protected Go v3 route](../ipc/remote-client.md#iphone-v3-on-a-paired-rio-host)
for paired clients. The [voice contract](../ipc/rio-voice-v3.md) owns feature
negotiation and admission. General, DCS and Fallon use the shared connection.
Integration retains its verified Core attachment for DCS.

At the coordinated Voice cutover ([VT-05](https://github.com/ryumiel/kiki/issues/1429)),
the [Voice v4 candidate](../ipc/rio-voice-v4.md) replaces Go v3 framing for
paired clients. Upgrade the authenticated stream in place. A single WebSocket
keeps control and binary audio ordered across interruption and handoff.
This preserves pinning, enrollment and relay grants. It leaves the separate
native v2 deployment and direct Character WebRTC playback unchanged.

The [native-client v2 contract](../ipc/native-client.md) remains a separate
compatibility path. Its TCP adapter reuses the local NDJSON framing and
rejects version mismatches. Plaintext v2 TCP provides neither authentication
nor encryption. Unix filesystem permissions apply only to the local socket.
The [remote IPC guide](../ipc/remote-client.md) owns transport selection,
network access and the limits of Mac and iOS qualification.

The iOS client reuses the existing Tauri React/Ionic presentation and Rust
worker in `kiki-desktop`. Its mobile library entry initializes client commands
only; desktop runtime, tray, provider and Core services are excluded by target
dependencies. The minimum deployment target is iOS 26.0. Native AVAudioSession,
AVAudioEngine and AVAudioConverter media cross a synchronous bounded C ABI;
Swift owns native memory, conversion, callback qualification and immediate
silencing. The iOS and macOS adapters share one
[Rust media policy](../../crates/kiki-desktop/src/media_policy.rs) for admission,
framing, logical counts, playback completion, deadlines and finalization. This
keeps lifecycle decisions consistent while each backend retains its native
capacity, generation and ownership guards.
The selected Xcode Swift compiler builds the bridge without a plugin dependency.
Foreground loss retires media immediately; explicit Connect/Recover is required
to establish fresh idle readiness.

Native audio uses Apple's Voice Processing in voice-chat mode. The client
exposes passive audio status without granting media or network authority. The
[native implementation](../../crates/kiki-desktop/ios/DeviceMedia.swift) owns the
engine lifecycle and observation mechanics; the
[module documentation](../../crates/kiki-desktop/src/README.md#ios-client-and-native-media)
explains its ownership boundary, and the
[remote guide](../ipc/remote-client.md#passive-audio-status) explains user-visible
limits. These local observations do not alter Rio wire contracts.

## Rationale

Keeping iOS client-only reuses the qualified Host experience and avoids
distributing provider credentials or domain execution. Separating the two
network boundaries lets iOS proceed without a remote DCS runtime. A LAN scope
and a shared application contract limit the initial deployment and maintenance
burden to the concrete paired-client use case. TCP reuses the existing byte-stream
codecs, bounded writer and Rust worker without introducing another framing layer.

A single-Mac first implementation isolates protocol and lifecycle failures from
iOS device integration while preserving the intended process boundary. iOS
foreground and interruption requirements still inform the evolving contract.
Exercising real peers while defining exchanges exposes unnecessary protocol
features and missing lifecycle behavior early.

## Rejected alternatives

- Add WebSocket framing to the original v2 client hop: TCP already fits that
  gateway and worker. The Go successor needs message boundaries for binary
  PCM alongside JSON without Base64 expansion.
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
26+ client implementation reuses that worker and protocol. The guide records
scoped physical LAN and Bluetooth route-recovery results with their limits.
The [remote-client spec](../specs/remote-client-voice-session.md) owns
behavior and physical qualification, including explicit voice reselection
for a retained Rio lesson. The [Activity/Capability decision](activity-capability-and-client-boundaries.md)
owns domain authorization and training truth; network connectivity grants no
additional authority.

The [Rio boundary](../arch/rio-boundary.md) owns intended topology.
Local socket transport remains independently owned by
[native-client transport](native-client-transport.md).
