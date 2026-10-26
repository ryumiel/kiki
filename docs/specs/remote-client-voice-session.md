# Remote Client Voice Session

**Status:** Accepted joint design and implementation of a minimal Mac remote
voice path, followed by LAN-only iOS delivery. The Mac TCP adapter, deterministic
conformance and scoped real-device loopback voice verification are completed.
The iOS 26+ Tauri client is implemented; physical iOS/LAN qualification remains
pending. Simulator and software conformance do not satisfy that gate.

## Purpose and scope

An iOS client connects to Rio on a user-managed local network. Kiki provides
client UI, PTT capture, and playback while Rio retains provider credentials,
conversation ownership, and domain execution authority.

The first network delivery supports local-network use only. Users who need
access from elsewhere arrange their own VPN or Tailscale connection. Kiki does
not install, configure, manage, or qualify those tools, and does not provide
public internet exposure, NAT traversal, relays, or a hosted service.

## Protocol reuse

Use the existing [native-client v2 contract](../ipc/native-client.md), codecs,
shared fixtures, and session lifecycle as the application protocol for the
network path. Implement a transport adapter and explicit connection/access
rules, not a parallel message schema or session state machine. Retain existing
message shapes and limits unless concrete implementation or test evidence shows
a necessary change; update the shared authority and affected consumers together.

Unix-socket paths, permissions, and macOS ACL checks are local transport rules.
They do not authenticate a network peer. The registered
[remote binding metadata](../../contracts/remote-client-v2.json) references shared
wire/audio limits while retaining existing Unix settings and behavior. A network-specific IPC guide
owns only binding/access differences and links to the shared message authority.

## First-delivery boundaries

Assume a user-managed trusted network. Public-network hardening and a general
security platform are outside this delivery. Do not require device enrollment
management, certificate infrastructure, account systems, discovery services, or
revocation administration without a concrete local-use requirement.

The connection/protocol design must state the actual bind/reachability and access
assumptions and the minimum setup the user performs. LAN-only scope is not a
claim that arbitrary LAN peers are authenticated or that network transport is
already protected. These facts must be described accurately without turning
hardening into a prerequisite project.

Reuse the existing single voice owner, explicit Start/PTT/End, interruption,
bounded media, and fresh-authority reconnect semantics from the
[native-client specification](native-client-voice-session.md). Preserve provider
credential ownership and rejection of invalid or stale inputs. Do not add
seamless device handoff, multi-user hosting, or background/lock-screen operation
unless the bounded iOS design identifies it as necessary for initial use.

Training state stays entirely on the Host: active card, drill progress, expected
response, and evaluation. iOS sends voice/control input and receives responses;
it does not maintain a training-state replica or synchronize progress. No
training-specific state protocol is required. The iOS delivery qualifies both
General conversation and one already-qualified local training drill through the
same client voice path.

Connection loss ends the voice operation under the existing bounded-loss rules.
For the first training delivery, the interrupted drill is abandoned; reconnect
requires explicit Start and a fresh drill. Do not resume or replay pending
speech. Persistent progress, offline training, cross-Host progress, and seamless
device handoff are outside this delivery.

Remote client design can proceed against General voice chat. A real training
journey is a final qualification input, not a prerequisite for client transport
design or a reason to introduce a remote training-state system.

## Qualification boundaries

The remote path must first be verified on one Mac through separate client and
Host processes using the intended remote transport over loopback. Verification
must exercise the actual gateway and Rio session engine; direct calls or the
existing private native socket do not establish remote-protocol conformance.
The Mac peer and iOS client use the same remote contract and connection
checks. iOS foreground and interruption constraints inform the evolving contract;
resolve constraints affecting an exchange before implementing that exchange.

- **Mac protocol conformance:** deterministic peers cover connection and version
  rejection, Start/PTT/End, control/media ordering, playback accounting,
  interruption, competing-client busy outcomes, malformed/oversized input,
  bounded queues and slow consumers, and connection loss during capture or
  playback. Reconnect obtains fresh authority and rejects stale/replayed input.
- **Mac voice verification:** real microphone capture and audible playback use
  the remote path for General and one already-qualified Host-owned drill.
  Disconnect abandons the drill; explicit Start begins a fresh drill. Existing
  native-path qualification does not substitute for this evidence.
- **Physical iOS qualification:** a real Mac Host and iOS device over LAN must
  qualify General and that Host-owned drill, device permissions and audio
  interruptions, foreground loss, network loss, and explicit fresh-drill
  restart. Loopback and simulator evidence cannot satisfy this final gate.

The [remote IPC guide](../ipc/remote-client.md#verification-and-qualification)
records completed deterministic conformance and the 2026-10-24 MacBook Air
acoustic General/Fallon/recovery observations separately. Synthesized pilot
stimulus used physical microphone/speakers; it was not a human pilot test.
The guide also records the current physical iPhone 12 mini General and continuous
Fallon acoustic passes, silent Home/foreground recovery, idle microphone/local
network denial with explicit recovery, and controlled TCP closes during capture
and playback. A real Training Host crash/restart also yielded an explicitly
fresh initial briefing. Subsequent self-paced lock and Siri checks established
scene retirement and stopped native media without automatic resumption, followed
by explicit idle recovery. Lock occurred after input release; Siri supplied no
dedicated audio-interruption callback evidence. Physical qualification remains
incomplete: headset route qualification is deferred and dedicated OS audio
interruption callback handling remains unqualified. Stop media and
attempt End while runnable on foreground loss; returning foreground or restoring
permission/route requires explicit
recovery and Start. The guide links the official Apple integration constraints
and owns the reproducible setup and remaining physical test procedure.

## Minimal Mac delivery and verification

The first implementation delivers a separate Mac client and the real Rio gateway
with connection/version checks, authoritative mode, Start/PTT/End, bidirectional
audio, playback acknowledgement, interruption, and fresh-authority recovery.
Reuse existing wire exchanges, codecs, and finite resource limits. Define the
minimum network connection procedure and implement its transport adapter with
consumer and actual-peer tests. Contract artifacts and the
remote IPC documentation must describe the implemented path in the same change;
a design document alone does not satisfy this delivery.

Connection, lifecycle, and wire choices are resolved together. Document transport
and access assumptions before implementing affected behavior; unresolved
architecture or access-policy choices are explicit decisions, not silent runtime
defaults. A separate design-only issue or fully completed wire specification is
not required. Existing message authority remains with the native-client contract;
document the network transport and access differences alongside implementation.
Client and Host must use the same supported remote protocol version; reject
mismatches explicitly before operation admission. No backward compatibility,
version negotiation, or old-peer fallback is required. Do not silently expose
the private Unix socket endpoint or assume its filesystem trust applies to
network connections.

Acceptance examples must cover connection, Start/PTT/playback, interruption,
End, unavailable Host, version mismatch, and disconnect followed by explicit
recovery. Include one Host-owned training drill and fresh-drill recovery after
connection loss, without a client-side training replica. Define
what requires Mac protocol conformance, Mac voice verification, simulator tests,
and physical Mac/iOS qualification as defined above.
The implemented transport is plaintext TCP with no authentication or encryption;
a configured destination is not an authenticated Host. One selected listener
feeds the existing single-owner session. See the
[remote guide](../ipc/remote-client.md) for access rules, runnable exchanges,
rejection evidence and qualification limits.

The [remote-client deployment ADR](../adr/remote-client-deployment.md) owns the
client-only and network-scope decisions. The [platform roadmap](../roadmap/pluggable-platform-architecture.md)
owns delivery order; [General voice chat](general-voice-chat.md) owns its existing
mode and readiness behavior.
