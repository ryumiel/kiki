# Activity and Capability Authorization

## Context

Kiki's DCS voice path already separates conversation from cockpit authority.
General conversation and military/naval radio practice for the F-14 audience
need domain permissions that do not depend on a running simulator or on which
capabilities happen to be connected.

## Decision

Activities express the user's purpose and determine permitted functionality.
General, Radio Training, and DCS are the accepted Activity direction.
Capabilities provide domain functionality and own domain state and validation;
registration or connectivity does not itself grant an Activity execution rights.

General and Radio Training do not require Core or DCS and cannot dispatch DCS
actions. Training owns the fixed scenario and lifecycle. Its Scenario Director
provides startup and per-turn context, coordinates speakers, generates role
dialogue through a text model, and chooses scenario actions and progression.
The Flight Instructor provides private semantic assessment and natural requested
coaching through Realtime. Instructor assessment and deterministic grading remain
private advisory evidence and do not gate the Director's decisions. Rio accepts
the Director's identified structured actions, including drill completion,
subject to stage and measured-playback prerequisites; arbitrary dialogue cannot
mutate state or replace fixed lesson facts.

The Role Voice Provider speaks simulated radio roles; MLX Audio is its initial
Mac-local implementation. The Flight Instructor speaks through Realtime. Rio
arbitrates these outputs, hides private routing and grading, and records whether
speech actually finished playback. End/loss discards both model conversations and
pending synthesis. Clients do not become owners of training state merely by
connecting. DCS uses its existing authoritative domain backend; this decision does
not relocate it.

These authorization boundaries do not require a generic capability registry or
live Activity switching. The first General delivery uses the smallest explicit
configuration seam; the [General spec](../specs/general-voice-chat.md) owns
selection, default, readiness, and lifecycle behavior. The
[training spec](../specs/radio-training.md) owns the limited drill state lifetime
and fresh-drill recovery behavior.

## Rationale

Separating Activity permission from capability availability prevents a connected
DCS backend from gaining unintended authority in another Activity. Keeping
scenario truth with the training domain prevents generated dialogue or client
state from replacing the selected exercise. Model-led evaluation permits natural
coaching and equivalent wording beyond literal reference checks, at the cost of
probabilistic semantic decisions that require live evaluation.

A direct local seam can establish these boundaries before a second concrete
consumer justifies a reusable framework. General proves independence from Core
before training adds domain behavior.

One Rio-authoritative Activity selection avoids a client presenting General
while its Host is configured for DCS. Process-scoped selection avoids introducing
live transition semantics before the first independent conversation works.
Keeping drill truth on the Host lets the same exercise use Mac or iOS audio
without a second state model; fresh-drill recovery bounds the initial lifecycle
without persistence or resume machinery.

## Rejected alternatives

- Require simulated Core for all voice use: retains a cockpit dependency for
  conversations that need no cockpit state or actions.
- Grant execution rights from registration or connectivity: exposes domain
  actions unrelated to the selected Activity.
- Build the registry and Activity switching before General: adds mechanisms
  unnecessary for its bounded behavior.
- Configure client and Host Activity independently: permits misleading mode and
  readiness presentation.
- Treat arbitrary dialogue or client progress as training state: bypasses the
  Host lifecycle and structured decision boundary.
- Make deterministic matching authoritative for semantic grading: limits natural
  coaching and acceptance of equivalent wording to the checker's patterns.

## Consequences

The authorization model is accepted direction, not implemented support. General
requires composition separation and authoritative mode reporting; existing wire
schemas remain unchanged until contract design lands. Training begins with
selected existing material and a direct integration, not a framework. The
[training specification](../specs/radio-training.md) owns drill acceptance
criteria; this decision does not assert specification or implementation
completion. Interface approval, runtime behavior, and physical qualification
require their own delivery evidence.

The [provider decision](conversation-provider-and-core-simulation.md) owns
provider, client-media, and cockpit authority. The independently changeable
[remote-client deployment decision](remote-client-deployment.md) owns iOS roles
and network boundaries; [native-client transport](native-client-transport.md)
owns local transport policy. The [Rio boundary](../arch/rio-boundary.md) owns
topology, and the [platform roadmap](../roadmap/pluggable-platform-architecture.md)
owns sequencing. These references do not make deployment choices part of
Activity authorization.

The older plugin RFC's trait system, raw-ingest relay, marketplace, and dynamic
loading are not required or accepted by this decision.
