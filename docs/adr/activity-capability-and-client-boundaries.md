# Activity, Capability, and Client Boundaries

## Context

Kiki's DCS voice path already separates Rio conversation ownership from Core
cockpit authority. General conversation and military/naval radio practice for
the F-14 audience need that voice foundation without a running simulator.
Future iOS access introduces a client network boundary independently of whether
domain execution moves to another machine.

## Decision

Activities express the user's purpose and determine permitted functionality.
General, Radio Training, and DCS are the accepted Activity direction.
Capabilities provide domain functionality and own domain state and validation;
registration or connectivity does not itself grant an Activity execution rights.

Rio implements the Host role, retaining conversation, provider, and operation
ownership established by
[the provider decision](conversation-provider-and-core-simulation.md).
Clients own user interaction and physical media. iOS is client-only: it does not
host Rio, provider credentials, or capability execution. Client-to-Rio transport
and remote capability transport are distinct design and trust boundaries.
The [remote-client scope](../specs/remote-client-voice-session.md) limits initial
iOS access to a user-managed LAN; wider access is the user's VPN/Tailscale
responsibility, with no public-network hardening project in this delivery.

General and Radio Training do not require Core or DCS. DCS remains a first-party
integration whose existing Core backend owns cockpit state and execution. A
future adapter must preserve that authority and uncertain-outcome/no-replay
semantics. Training owns scenario truth rather than treating generated dialogue
as authoritative domain state.

The first General delivery uses explicit process configuration rather than a
runtime Activity framework. Rio owns the selected mode; the client learns it
through a single-version protocol, not independent local configuration. The
[General spec](../specs/general-voice-chat.md) owns exact selection, default,
readiness, and version-mismatch behavior. These architectural boundaries do not
require a capability registry in that delivery.

Client and Host must use the same supported version of their selected protocol.
Backward compatibility and version negotiation are not delivery requirements;
mismatches are rejected explicitly. Existing DCS behavior remains supported on
the current matching software pair; preserving it does not imply old-wire support.

Training remains Host-owned. Client connectivity does not replicate scenario
state or evaluator results into a client authority. The
[training spec](../specs/radio-training.md) owns fresh-drill recovery; the
[remote-client spec](../specs/remote-client-voice-session.md) owns its iOS journey.

## Rationale

Reusing Rio and the existing native session lifecycle limits regression risk and
lets General prove independence from Core before training adds domain behavior.
Separating Activity permission from capability availability prevents a connected
DCS backend from gaining unintended authority in another Activity.

One authoritative mode avoids a client presenting General while its Host is
configured for DCS. Process-scoped selection avoids introducing live transition
semantics before the first independent conversation works. Separate client and
capability transports let iOS access proceed without a remote DCS runtime.

A single supported protocol version lets Host and client evolve together without
maintaining fallback decoders or negotiation machinery. Keeping the drill on the
Host allows the same exercise to run through Mac or iOS audio without another
state model. Fresh-drill recovery keeps the first delivery bounded.

## Rejected alternatives

- Require simulated Core for all voice use: retains a cockpit dependency for
  conversations that need no cockpit state or actions.
- Replace Rio with a new Host daemon: duplicates existing lifecycle ownership.
- Build the registry and Activity switching before General: adds mechanisms
  unnecessary for its bounded behavior.
- Configure client and Host mode independently: permits misleading mode and
  readiness presentation.
- Treat every capability boundary as a network boundary: couples domain
  separation to deployment and unnecessarily blocks local training.
- Put provider or capability execution on iOS: contradicts the client-only
  boundary and distributes credentials and session authority.
- Support old protocol peers or negotiate versions: unnecessary maintenance for
  the initial paired-client delivery; explicit mismatch errors are sufficient.
- Synchronize training progress to clients: duplicates state ownership without
  an offline or cross-Host requirement.

## Consequences

The selected architecture is not yet fully implemented. General requires
composition separation and native-client mode reporting; existing wire schemas
remain unchanged until the contract design lands. The
[Rio boundary](../arch/rio-boundary.md) distinguishes current and intended shape.

Training begins by adapting existing material under the
[training scope](../specs/radio-training.md), not by implementing a framework.
The selected drill/feedback lifecycle and minimal LAN client/media contract
need detailed specifications before implementation slicing. Live Activity
transitions, persistent learning systems, and generalized client security
infrastructure are not first-delivery prerequisites. The [platform roadmap](../roadmap/pluggable-platform-architecture.md)
owns their sequencing. Acceptance of this direction does not claim that the
older plugin RFC's trait system, raw-ingest relay, marketplace, or dynamic
loading is required or accepted.
