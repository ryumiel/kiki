# Remote Client Voice Session

**Status:** Accepted joint design and implementation of a minimal Mac remote
voice path, followed by LAN-only iOS delivery. The Mac TCP adapter, deterministic
conformance and scoped real-device loopback voice verification are completed.
The iOS 26+ Tauri client and scoped physical iOS/LAN qualification are complete.
The [remote guide](../ipc/remote-client.md#physical-ios-qualification-summary)
records the tested configuration and limits. Simulator and software conformance
do not substitute for physical evidence.

## Purpose and scope

An iOS client connects to Rio on a user-managed local network. Kiki provides
client UI, PTT capture, and playback while Rio retains provider credentials,
conversation ownership and task admission. Core owns simulator execution.

The first network delivery supports local-network use only. Users who need
access from elsewhere arrange their own VPN or Tailscale connection. Kiki does
not install, configure, manage, or qualify those tools, and does not provide
public internet exposure, NAT traversal, relays, or a hosted service.

## Protocol reuse

Paired clients use [protected Go Rio v3](../ipc/rio-voice-v3.md).
Negotiate features on the authenticated connection. The retained
[native-client v2 contract](../ipc/native-client.md) describes the separate
compatibility adapter and its shared message shapes and limits.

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

On the protected path, the [native Training owner](../adr/standalone-training-state-ownership.md)
holds the active scene, expected response and drill progress. A voice-only
attachment carries media and playback receipts without replicating the scene.
A media handoff can preserve the drill while its owner remains attached.
Owner loss requires fresh selection and Start. Do not replay pending speech
or restore progress from a previous owner.

## Qualification boundaries

The original v2 qualification below covers its recorded configuration.
For protected sessions, test owner loss separately from voice interruption
using the [shared conversation scenarios](shared-rio-conversation.md#acceptance-scenarios).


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

Stop media and attempt End while runnable on foreground loss. Returning
foreground or restoring permission, route or connectivity requires explicit
recovery and Start. Qualification must distinguish observed scene retirement
from a dedicated audio-session interruption callback and must not claim either
without evidence.

The [remote IPC guide](../ipc/remote-client.md#verification-and-qualification)
owns reproducible setup and the qualification summary. Recorded successes do
not waive uncompleted acceptance cases or qualify additional devices and routes.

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
not required. The selected transport determines message authority. Reject incompatible
peers before operation admission. Do not silently expose
the private Unix socket endpoint or assume its filesystem trust applies to
network connections.

Acceptance examples must cover connection, Start/PTT/playback, interruption,
End, unavailable Host, version mismatch, and disconnect followed by explicit
recovery. Include a Training drill and fresh-drill recovery after owner loss. Define
what requires Mac protocol conformance, Mac voice verification, simulator tests,
and physical Mac/iOS qualification as defined above.
The retained v2 TCP transport is plaintext. Use protected v3 for paired
clients. See the
[remote guide](../ipc/remote-client.md) for access rules, runnable exchanges,
rejection evidence and qualification limits.

The [remote-client deployment ADR](../adr/remote-client-deployment.md) owns the
client-only and network-scope decisions. [General voice chat](general-voice-chat.md) owns its existing
mode and readiness behavior.
