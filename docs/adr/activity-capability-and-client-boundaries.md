# Activity and Capability Authorization

## Context

Kiki's DCS voice path already separates conversation from cockpit authority.
General conversation and military/naval radio practice for the F-14 audience
need domain permissions that do not depend on a running simulator or on which
capabilities happen to be connected.

## Decision

An activity expresses the user's purpose and determines permitted functionality.
Rio owns the shared activity selection and routes invocations to the authorized
publisher. General Conversation, Flight Training, and DCS use distinct domain
permissions. A capability is a function offered by a provider. Its publisher
owns the definition, current availability, final validation, execution, and
outcome. Dispatch requires both activity permission and a current authorized
provider. Voice ownership and the process that started Rio confer neither.

General Conversation and Flight Training operate independently of Core and have
no DCS execution authority. The
[Training state ownership decision](standalone-training-state-ownership.md)
defines the authoring attachment, generic task execution, and playback credit.

A client-provided read-only activity has a client-owned definition, context
and executor. Rio owns the shared selection and each started incarnation.
Registration supplies the definition and scopes its tools to the incarnation
created by explicit Start. A successor attachment can register a definition
again and start a fresh incarnation. See the
[client activity protocol](../ipc/rio-voice-v3.md#client-provided-activity).

The shared conversation can have a base definition author separate from any
activity owner and any media owner. Its grant comes from an active protected
enrollment or verified supervised attachment. One attachment holds the
authoring grant at a time. Replacement requires its current incarnation and
revision, and retirement leaves the slot vacant until explicit registration.
Rio admits each eligible input against an immutable revision and only shares
its source fact with that author. See the
[base definition protocol](../ipc/rio-voice-v3.md#base-definition-authoring).

Session-private model work has its own protected attachment grant. Rio
binds the admission, dispatch claim, and terminal result to the requesting
attachment and conversation. That grant carries no public output, activity
selection, or capability invocation authority. See the
[session-private task protocol](../ipc/rio-voice-v3.md#session-private-model-tasks).

### Provider authority

Core publishes DCS queries and cockpit or radio actions and remains the authority
for simulator state and execution. Integration supplies the DCS/VR experience,
verifies the local Core instance it runs before registering it, and relays that
Core's publications, invocations, and results. Integration registers its
activity definition with the current Core publication. Frontend and Integration
can each publish and execute their own device capabilities. Independently connected
modules use their own paired installation and publish their own capabilities.

When Integration designates DCS instructions, it publishes references as
part of the Activity definition. Rio resolves them under its local Memory
permissions. Peers that cannot preserve the designation must fail publication.
The [DCS Core relay](../ipc/rio-voice-v3.md#dcs-core-relay) defines the wire rules.

For [mapped reads](../ipc/core-rio.md#query-result-migration), the Activity
defines public result keys and explicitly maps eligible read-only keys to
published observations. Core owns qualification and domain calculations.
Rio may answer the original call from that publication only when it can
reproduce the result with current proof and permitted clock projection.
Mission time is the first eligible read. An evidence gap permits one call
to the still-authorized original provider. Replacement ends both options.
Local completion creates no provider invocation or independent grant.

Integration alone interprets verified simulator bindings. It gives each context
incarnation an opaque identity and orders observations when it accepts a
verified snapshot. This keeps simulator semantics local and prevents a delayed
result from restoring superseded evidence. Rio compares owner, publication,
context and dependency tokens independently of call settlement. Peers must
agree on the [scoped profile](../ipc/rio-voice-v3.md) before registration
because a typed legacy binding cannot prove this ordering.

When Integration carries both observations and input, it orders their
delivery on the shared connection. Rio uses the valid evidence available
at [input completion](../ipc/rio-voice-v3.md#input-completion-and-scope).
This responsibility leaves the transmit route and its authority with Core.

Rio binds a hosted Core registration to the paired Integration enrollment and
its current authenticated connection. Calls for that registration go back over
that connection. The grant covers the verified local Core that Integration runs.
Integration holds the Core grant. Rio cannot use a separate direct Core route.
Pairing, supervisor admission, device identity, and self-reported provider names
or capability IDs confer no Core authority. Revocation retires the enrollment's
grants even if a later enrollment presents the same identifiers.

Desktop apps on the same Windows or macOS account share a locally generated,
persisted random device identity. A common initialization routine reads the
identity from the current user's local Kiki data directory. First use atomically
publishes one complete value without replacing an existing one, so concurrent
launches enroll with the same stored value. The file holds only the device
identity. Rio uses the recorded association for routing. Display names and
network addresses carry no evidence of locality. Pairings and credentials
remain installation-scoped. A device identity grants no access to another
installation.

A valid publication atomically replaces one authorized logical provider's
complete capability set on its current connection. Omitted capabilities are
withdrawn and an empty set withdraws all of that provider's capabilities. Rio
retains the previous set on invalid input. Core and Integration have separate
sets even when carried over one connection. A superseded attachment loses
authority to update state or complete calls for the current attachment.

The publisher classifies each definition for read-only use. On read-only routes
Rio exposes only explicitly read-only capabilities and rechecks the current
definition and route immediately before dispatch. The executor independently
validates the actual operation, arguments, permissions, and current state. Core
checks the current simulator binding and applicable mission and seat context.
Publication cannot extend the route's permissions. Rio can route a newly
published capability within the supported tool model without a name-specific
change.

### Dispatch and replacement

Rio binds work to the original conversation, selection when applicable, provider
publication, and authenticated connection. It rechecks that binding at dispatch,
including for tool decisions made before recovery. Integration closes local
dispatch on Core loss and suppresses old publications. When replacement uses
the same connection, withdrawal must take effect and earlier calls must be
accounted for before Integration publishes fresh state for the verified
replacement. Integration pins local work to the verified original Core instance
and checks that binding at the actual write. Retired work cannot reach the
replacement, including work queued before Core loss or an attachment change.

Only the expected provider on the original connection can settle its pending
invocation, once. Loss of that connection retires its pending dispatch and result
authority. The [shared conversation spec](../specs/shared-rio-conversation.md)
owns selection, device routing, recovery, and the pilot-visible outcome rules.

The first standalone General delivery uses the smallest explicit configuration
seam. The [General spec](../specs/general-voice-chat.md) owns
selection, default, readiness, and lifecycle behavior. The
[training spec](../specs/radio-training.md) owns the limited drill state lifetime
and fresh-drill recovery behavior.

## Rationale

Integration can see changes still waiting for the next publication interval.
Rio cannot distinguish a quiet publisher from a pending change. Using the
existing ordered writer lets Rio process the input without a round trip.

Separating Activity permission from capability availability prevents a connected
DCS backend from gaining unintended authority in another Activity. Keeping
scenario truth with the training domain prevents generated dialogue or client
state from replacing the selected exercise. Model-led evaluation permits natural
coaching and equivalent wording beyond literal reference checks, at the cost of
probabilistic semantic decisions that require live evaluation.

A designated guide changes how Rio must interpret the Activity. Removing
it would let a user start a different Activity under the same name.
References keep the choice with Integration while Rio retains control of
which local revision it may read and use.

A shared conversation needs to route to the same simulator while voice moves
between devices. Keeping capability ownership with the executor gives it the
context to reject stale or unauthorized work. Separate provider sets let a Core
restart leave the app's own functions available. Binding queued work to the
original instance prevents a replacement Core from inheriting earlier actions.

One Rio-authoritative activity selection keeps the clients in agreement. The
standalone General delivery can establish its boundary with process-scoped
selection before shared conversations add live transitions.
Keeping drill state in the native Training owner ties progression to the
client that observes playback. Rio coordinates task execution and delivery.
A new owner starts a fresh drill so delayed results cannot advance a new scene.

A common result lets the caller use the same evidence rules while avoiding
a round trip for a qualified observation. Matching a name or finding one
field cannot establish either authority or coverage of a composite read.

## Rejected alternatives

- Keep strict periodic pacing at input completion. A recent retune could
  leave Rio using the previous channel roster for the new input.
- Wait or query from Rio on each input. Waiting adds latency without proving
  freshness across connections, and a query can sample a later state.

- Negotiate instructions separately or retry without them. A separate
  capability cannot make a required guide optional. Retrying a reduced
  definition would silently change what the user selected.
- Require simulated Core for all voice use: retains a cockpit dependency for
  conversations that need no cockpit state or actions.
- Grant execution rights from registration or connectivity: exposes domain
  actions unrelated to the selected Activity.
- Treat Integration as the DCS executor: obscures the Core instance responsible
  for current simulator state and final validation.
- Route DCS to the current voice device: a handoff could silently change the
  simulator answering questions or executing actions.
- Classify the read-only surface by tool name in Rio: every new capability would
  need a Rio change and name alone cannot establish the operation's permissions.
- Build the registry and Activity switching before General: adds mechanisms
  unnecessary for its bounded behavior.
- Configure client and Host Activity independently: permits misleading mode and
  readiness presentation.
- Treat arbitrary dialogue or client progress as training state: bypasses the
  native owner’s lifecycle and structured decision boundary.
- Make deterministic matching authoritative for semantic grading: limits natural
  coaching and acceptance of equivalent wording to the checker's patterns.

## Consequences

Rapid inputs with distinct changes can increase publication traffic.
The delivery order covers valid changes Integration has acquired on the
same connection. Core may already have updated the World Model while
Integration cannot yet sample it. Independent connections have no common
ordering guarantee.

Definitions without a guide remain compatible. Deployments that designate
a guide need peers that can publish and consume the complete definition.

Rio can complete [mission time](../ipc/rio-voice-v3.md#mapped-query-completion)
from the same authorized publication. Core still executes other DCS
queries and immediate action verification. Older publications without
a clock mapping continue to serve the original query through Core.

Integration holds the verified Core connection and interprets simulator
bindings. Rio owns activity selection and routes calls to the authorized
provider. Core validates and executes simulator requests. See the
[Rio boundary](../arch/rio-boundary.md) for these responsibilities.
OpenAI and Grok use the same activity and provider checks. Wire
definitions and verification belong with their implementing changes. The
[training specification](../specs/radio-training.md) owns drill acceptance
criteria. The [Training state ownership decision](standalone-training-state-ownership.md)
owns application placement and its migration boundary.

The [application roles decision](application-roles-and-local-administration.md)
owns Integration's embedded runtime and local configuration. The
[provider decision](conversation-provider-and-core-simulation.md) owns
provider, client-media, and cockpit authority. The independently changeable
[remote-client deployment decision](remote-client-deployment.md) owns iOS roles
and network boundaries; [native-client transport](native-client-transport.md)
owns local transport policy. The [Rio boundary](../arch/rio-boundary.md) owns
topology. These references do not make deployment choices part of
Activity authorization.

The older plugin RFC's trait system, raw-ingest relay, marketplace, and dynamic
loading are not required or accepted by this decision.
