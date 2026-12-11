# Rio Boundary

This document defines the architectural boundaries and dependency rules for **Rio**.

## Kiki Rio v3 and its clients

The standalone Go v3 service accepts one local client over loopback. When
`-provider` is omitted, its CLI uses the deterministic provider, which returns
fixed PCM for development and verification. The standalone service supports
two live General Conversation routes. Setup and verification are documented
for [Grok Realtime Voice](../../kiki-rio/README.md#grok-realtime-voice) and the
[OpenAI personal route](../../kiki-rio/README.md#openai-personal-route).
On a [paired Rio host](../ipc/remote-client.md#dcs-and-fallon-on-a-paired-rio-host),
the client selects an activity on the protected connection. Integration
publishes its verified Core. The native client provides the Fallon activity.

The deterministic standalone route owns its lifetime independently of its
voice attachments. Its [local lifecycle channel](../ipc/rio-local-lifecycle.md)
serves the host OS account. The macOS Frontend can select the standalone
service with an [explicit v3 loopback endpoint](../ipc/remote-client.md#run-v3-on-one-mac).
The [v3 lifecycle](../ipc/rio-voice-v3.md#provider-and-client-migration-requirements)
defines End, detachment and recovery for that connection. Managed attachment and
shared-session membership follow the [migration sequence](../roadmap/kiki-rio.md).

In the shared-service design, Frontend is the general client and Integration
is the specialized Windows DCS/VR client. Each owns its UI, devices, prompt
preferences and local settings. Core supplies DCS readings and executes DCS
actions. Integration verifies and relays the Core it runs. Rio uses Core readings
to answer flight-status questions, and Frontend displays the answer. Rio
owns conversation history, activity selection, provider sessions and shareable
service settings. A module provider owns its state and command execution.

Rio admits an explicit selection and tracks its lifetime. Clients can display
commands from their advertised definitions. Each client must implement any
specialized views it presents. See the [activity and capability decision](../adr/activity-capability-and-client-boundaries.md)
for publication and execution authority, the [shared-service requirements](../specs/shared-rio-conversation.md)
for client behavior, and the [migration sequence](../roadmap/kiki-rio.md) for delivery.

## Definition
Rio is the orchestration layer of the system. It handles high-level intelligence,
voice interaction, prompt construction, and best-effort intent recognition.
Its DCS integration depends on Core-owned contracts and state; the intended
General and Radio Training compositions do not require Core.

## Boundary Summary

- Core owns simulation adapters, world-model semantics, deterministic intent validation, and command execution.
- Rio owns conversational UX, transcription/orchestration, and tool-selection logic.
- Rio is not allowed to bypass Core contracts or recreate simulation semantics inside Rio.

Core's local cockpit voice fast path uses Vosk to recognize configured phrases.
Its grammar and recognition thresholds govern that local route. When a request
reaches Rio, the model selects a function and proposes arguments from the
pilot's request, conversation context, and advertised tool names, descriptions,
and parameter schemas. Tool identifiers address registrations. A pilot can
request an action in their own words. Rio validates the selected registration,
arguments, and applicable user approval before dispatch. The provider checks
its execution authority and availability immediately before acting.

Core also owns observed mission occurrence and player Binding. Its
[context reducer and protocol](../ipc/core-rio.md#observed-mission-context)
atomically withdraw stale facts and fence unsent actions. Rio captures that Binding
with a turn, cancels obsolete responses/continuations and owns provider history
reset. Seat-only changes retain discussion; mission/generation changes reset it.
These transitions are attached only in the DCS composition and introduce no Core
resource or lifecycle dependency into General or Training.

Fixed navigation uses the same [read-only query ownership](../ipc/core-rio.md#fixed-references-and-relative-geometry).
Core admits source publications, normalizes fixed-reference meaning and computes
horizontal true geometry from explicit inputs. Rio's navigation tool consumes the
shared turn client and checks revision/source qualification before first result
acceptance. It never derives missing positions, substitutes mission-editor data
for live route correspondence or creates a separate query budget.

## Read-only context

Detailed cockpit lookup follows the
[read-only context protocol](../ipc/core-rio.md#detailed-cockpit-reads). Core owns
catalog interpretation, physical units, source qualification and atomic
observation identity; Rio owns selectors and turn-scoped admission. The shared
Rio query client and turn object serve both ordinary and native conversations,
separately from action dispatch. Additional query families reuse those bounds
and cancellation semantics instead of creating independent admission owners.

Core owns radio history, mission association, cursor authority and coverage.
Rio can query radio history through the shared Core query path. The
[interaction model](../specs/interaction-model.md#relevant-captured-traffic)
owns pilot-visible behavior and the [IPC protocol](../ipc/core-rio.md#captured-radio-history-and-replay)
owns replay and coverage limits.

## External Markdown memory

The configured branch and literal Markdown path supply a typed reply
preference under the
[external memory decision](../adr/external-markdown-memory-authority.md).
The [foreground OpenAI composition](../../kiki-rio/internal/riocomposition/external_memory.go)
snapshots the selected entry with its source path
and full revision when it admits input. An accepted refresh can change the
next eligible turn. It leaves prior turns scoped to the revision they
observed and has no path to speech, provider invocation or tool dispatch.

The worker persists the last usable snapshot, bounded turn provenance and
private candidates in the operator's local state. A new candidate binds the
retained source turn to the revision it actually observed. The worker
conditionally publishes a one-path correction with a receipt in the same
commit, then reconciles an uncertain push against
accepted history before attempting publication again. Any intervening
revision holds a stale proposal for reconsideration. Scope, authentication
and operator commands are documented in the
[Rio setup guide](../../kiki-rio/README.md#external-markdown-memory).

## Conversation and media providers

Voice setup establishes provider transport and audio settings with empty
instructions and offers. Rio can accept connections and activity definitions
before an application supplies a conversation policy. The Kiki launcher
installs the General definition and authorized conversation offers for its
realtime General paths. For registered activities, the selected module
supplies the instruction text, definition revision, and catalog.
The service adds authorized context as data and checks the captured publication
again before execution. OpenAI encodes the definition on its response request.
Grok installs the same definition before committing audio and before a tool
continuation. A continuation keeps the admitted instructions and only the
offers authorized at that stage.

| Policy | Owner and source |
| --- | --- |
| Registered instructions and capabilities | The [client activity owner](../../kiki-rio/internal/voice/client_activity.go) or the [Integration publication](../../crates/kiki-runtime/src/application/integration/activity.rs) supplies the definition and catalog. |
| General conversation and application tools | The [Kiki interaction policy](../../kiki-rio/internal/kikiapp/interaction.go) supplies General preferences and service-owned offers where the application enables them. OpenAI General retains its end tool. |
| Standalone Core compatibility | The [DCS route](../../kiki-rio/internal/voice/dcs_interaction.go) supplies the admitted definition, verifies authority and qualifies observations against Core. |
| Pilot alerts, flight notes and mission reminders | The protected Integration module owns operation-scoped policy and retained notes when negotiated. Core supplies mission time and executes its verified timer calls. Rio carries scoped results and schedules notices with its normal input and playback rules. The [Go Core module](../../kiki-rio/internal/coremodule/pilot_policy.go) serves older peers. |
| Training composition | Frontend and Integration use the same [native Training owner](../../crates/kiki-desktop/src/client_training.rs) for role inputs, scene and progression. Rio runs generic model tasks, speech synthesis and playback receipt validation. Standalone Training requires the protected owner before voice Start. |
| Provider encoding and settlement | The OpenAI and Grok codecs own event shape, correlation and history edits. The client activity model task forwards correlated argument deltas only for opted-in public output. Rio owns cancellation and settles already dispatched effects under their original authority. |

The [CLI composition](../../kiki-rio/cmd/kiki-rio/integration.go) installs
Core policy for the manual, paired, and supervised paths. Rio's voice
package uses Core transport data and a turn interface from
[Core wire](../../kiki-rio/internal/corewire/turn.go).
The manual Core path requires the explicit `--connect-core` launch option. The
[Core module](../../kiki-rio/internal/coremodule/manual.go) owns the standalone
loopback endpoints, peer credential proof, and Core transport. The
[module turn](../../kiki-rio/internal/coremodule/turn.go) validates the
binding, supplies instructions and authorized tool descriptors, verifies
scoped observations, and settles dispatched Core calls. The voice service
owns the peer and playback lifetimes and passes the composed turn to either
provider. Paired and supervised Integration use the same relay handling after
attachment verification. The [Core module](../../kiki-rio/internal/coremodule/publication_policy.go)
provides relay catalog validation and result interpretation. Shared relay
processing checks attachment authority, publication and generation binding before
dispatch. It settles late or uncertain effects using the original call and
conversation identities. Integration evaluates the condition observations and
owns the alert text when the notice feature is negotiated. Rio bounds, queues
and retires the resulting notices against the verified publication and active
operation. Older peers and manual Core snapshots use the compatibility policy.
See the [protected relay contract](../ipc/rio-voice-v3.md#dcs-core-relay).

The [provider input type](../../kiki-rio/internal/interaction/definition.go)
carries the admitted revision inside Rio. The adapters encode instructions and
offers for the provider and use the admitted route for proposal correlation.
Core remains the authority for execution and observation validity. Foreground
standalone OpenAI General applies external reply preferences.

Offline adapter fixtures verify neutral device context, intent arguments,
publication replacement, and suppression of replayed timer calls. Live model
behavior, provider feature parity and physical playback require separate
qualification.

[ADR-021](../adr/conversation-provider-and-core-simulation.md) assigns the
OpenAI Realtime session directly to Rio. Rust owns devices, capture/playback,
PTT and client transport; the frontend owns controls and presentation. Rio owns
admission, conversation policy, provider operations and credentials. Core remains
the only cockpit authority.

### Integration reply retirement

On the Grok and OpenAI Integration routes, Rio admits PTT input only while the
selected provider and the runtime audio connection are ready. The press owns
its radio context and release. Closing a capture socket after its final frame leaves the
released utterance intact. Losing the admitted runtime connection fences it.
The coordinator reports a matched output terminal or connection loss while it
still owns the corresponding output records.

An interrupting press fences the old response immediately. Rio holds at most
one interrupting utterance, bounded by size and retirement time. If generation
is active, Rio requests cancellation while it waits for the matching terminal.
A response that has already finished generating needs no cancellation. Rio can
reuse the conversation when a measured checkpoint identifies the exact audio
item and segment, and the provider confirms the segment-relative millisecond
cutoff. Release and retirement confirmation can arrive in either order. Rio
submits the held input once both have arrived and the retirement still belongs
to the current output.

Rio retains each admitted output token until its matched terminal or recovery.
A press fences all outstanding output; multiple unreconciled outputs make
playback unknown. A confirmed checkpoint retirement excludes that token from
later checkpoint selection while its terminal remains pending. Unexpected
aborts recover even while input is held; an interrupted terminal is expected
only for an intentionally fenced token.

An interrupted terminal may carry the [playback checkpoint](../ipc/core-rio.md#terminal-playback-checkpoint);
the [audio guide](../ipc/desktop-rio-audio.md#windows-playback-checkpoint-qualification)
describes endpoint qualification and its limits. Rio sends no truncation for
unknown playback. Unknown playback, ambiguous
retirement, provider errors and missing confirmation cause a fresh conversation
on the selected provider and a visible loss-of-continuity notice. Rio discards
the held input and waits for a fresh press and release after readiness. Late
provider events cannot attach to that turn. Confirmed Core outcomes keep their
original identity and are never replayed.

### Deployment and resource matrix

The [Go Rio service](../../kiki-rio/README.md) provides deterministic and
live provider routes. The [v3 voice protocol](../ipc/rio-voice-v3.md) defines
client attachment and media lifecycle. Core owns DCS execution and observations.
Frontend and Integration own their local devices and UI.

Deployment must select one Rio owner: local runtime supervision or an external
service, never both. Simulation already omits supervision. An external-owner path
for the ordinary runtime is future work. The local supervisor retains each child
it starts until it confirms termination. Retirement closes launch admission and
routes a child returned by an in-flight spawn directly to cleanup. On Unix the
child waits for launch permission before exec. On Windows the supervisor creates
the suspended child inside its job before resuming it. If cleanup
cannot be confirmed within the deadline, the supervisor reports the failure and
retains the child in its custody. The headless lifecycle owner includes this stop
in its shared Quit result and retains the supervisor through process exit if
termination is unconfirmed.

Windows Integration Settings saves the Rio provider choice in the local
profile. Dashboard shows observed status and links to the editor. Applying an
effective change while running replaces the supervised Rio process.
Applying while stopped saves the choice for Start. The switch keeps Core, DCS,
and the runtime audio configuration in place.

Provider status comes from a private stdout stream owned by the supervisor. A
status update must match both the supervised launch identifier and its selected
provider. A replacement starts with fresh status. Ready requires the voice
session, runtime playback connection, and an installed desktop capture writer
for that launch. Integration connects the capture bridge before the first PTT
press. The Core–Rio connection indicator reports separately. Integration stores
the OpenAI auth file path with the provider choice and passes it to the existing
adapter when launching OpenAI.
Integration Settings and the supervisor handle only the path. The credential stays under
the existing Rio adapter's ownership.

## Intended Activity and Capability transition

[Activity and Capability Authorization](../adr/activity-capability-and-client-boundaries.md)
owns domain authorization and alternatives. The
[provider decision](../adr/conversation-provider-and-core-simulation.md) owns
Host/client authority, and the [remote-client deployment decision](../adr/remote-client-deployment.md)
owns iOS roles and network boundaries. Rio is the Host: its existing
session engine retains provider connections, operation identity, admission,
interruption, and outcome ownership. Clients retain UI, capture, and playback.
Activities select purpose and permissions; capabilities own domain state and
validation. Connectivity alone never authorizes a tool.

The initial standalone [General mode](../specs/general-voice-chat.md) runs
without Core resources or domain action tools and uses the existing
session/native media lifecycle. Authoritative mode reporting
uses the accepted native contract. Desktop behavior and joined physical
qualification remain separately owned requirements. The normal DCS
composition remains available; no DCS implementation relocation is required.

On a protected shared connection, device and DCS Core tool publication is
v2-only, with no v1 fallback. Once Rio and the publishing app support v2,
the provider can implement a new tool and publish its complete catalog on the
existing connection. Rio accepts the tools and their context together. New
tool names and arguments within the negotiated schema require no Rio rebuild
or redeployment. Replacing one provider's catalog leaves the others available.
See [device publication](../ipc/rio-voice-v3.md#device-capabilities) and
[Core publication](../ipc/rio-voice-v3.md#dcs-core-relay) for negotiation and
execution rules.

Radio Training later supplies a domain capability independent of Core; DCS uses
an adapter around its existing authoritative backend. A minimal capability seam
is justified by those consumers, not by hypothetical plugins. The iOS Tauri
client connects
as a client to Rio; client networking is separate from remote DCS/capability
execution. The first [training scope](../specs/radio-training.md) reuses selected sibling
content through a minimal local integration; a registry is not required first.
The initial [iOS scope](../specs/remote-client-voice-session.md) is LAN-only, with
wider VPN/Tailscale connectivity managed by the user. The Scenario Director
proposes tower behavior and scenario transitions from the finalized shared
transcript. The Flight Instructor assesses privately
in parallel and provides requested natural coaching; advisory reference checks
never gate tower output. Both semantic roles receive shared lesson acceptance
policy and private reference observations. The Role Voice Provider supplies
local MLX role speech.

A dedicated live transcription session receives microphone frames during PTT.
Provisional text is associated with its capture. The Director may generate private
candidates from stable, complete-looking partials during PTT using isolated response
context, with dialogue prefixes feeding bounded local phrase synthesis. Release, matching finalized input and
a complete validated tower routing header gate early phrase publication. The
Director may continue generating while the first phrase plays. Final action and
prefix consistency remain required before successful generation or delivery
completion. Contradiction after playback begins ends the drill; mismatches
before admission cancel the obsolete request and prepared audio. Scoped
cancellation recovers the Director connection before replacement work;
interruption recovery completes before another capture is admitted. Provisional input cannot authorize
public audio, heard history or progression. The Director's text session and the
Instructor's private assessment session can work concurrently. Public Instructor
speech uses a separate persistent Realtime voice session so private assessment
cannot occupy or delay the tower's playback entitlement. Director and Instructor
use minimal reasoning where configured, without a cloud latency guarantee.

The native Training attachment keeps the paired scene across a media pause
or handoff. Rio fences retired operations and validates playback receipts.
The owner advances the drill on a verified receipt for its current
reservation. Private assessment failure marks evidence unavailable and leaves
tower playback available. See the
[Training state ownership decision](../adr/standalone-training-state-ownership.md)
for the owner lifetime.

The standalone [Fallon Training route](../../kiki-rio/README.md#fallon-training)
uses the same native owner through a protected profile. Listener readiness
is independent of drill admission and provider setup.

The training spec defines the first drill, implemented through the directed
adapter and native client. Runtime support does not establish completion of its
live, desktop, or physical qualification. The network adapter reuses the native-client v2 messages, codecs, and session
lifecycle through the implemented Mac TCP adapter. Separate Mac client and Host
processes have deterministic conformance and scoped physical loopback evidence;
the [remote guide](../ipc/remote-client.md#verification-and-qualification) records
qualification and its limits. The implemented iOS 26+ client uses that
same application contract over TCP, with a client-only mobile entry and native
Swift media behind the shared Rust worker. The remote guide records scoped
physical iOS/LAN qualification. Network binding and
access rules are explicit additions; local socket permissions do not provide
network authentication. The private native socket
remains a distinct transport; its existing qualification does not qualify the
remote path. The [remote deployment decision](../adr/remote-client-deployment.md)
owns this boundary and the [remote spec](../specs/remote-client-voice-session.md#qualification-boundaries)
owns Mac and physical iOS verification requirements.
The [platform roadmap](../roadmap/pluggable-platform-architecture.md)
owns sequencing; the earlier plugin RFC does not define this accepted transition.

## Strict Boundaries
To maintain system modularity and prevent tight coupling with simulation-specific protocols, the following boundary rules are enforced:

### 1. No Simulation Dependencies
Rio **MUST NOT** have any direct dependency on:
- **DCS-BIOS**: Low-level cockpit telemetry protocol.
- **VAICOM PRO**: Comm automation and patching logic.
- **DCS Lua**: Game-side script integration.
- **DCS patcher internals**: install mutation, elevation flow, backup recovery, or patch-state management from `crates/kiki-tools`.

*Reasoning: simulation-specific logic is the sole responsibility of the Core. Rio should remain simulation-agnostic where possible.*

### 2. Contract-Only Communication
Rio communicates with Core exclusively via the Core-owned contracts and surfaces.
The intended native-client boundary grants clients no direct Core tool access.

- **Command path**: WebSocket JSON IPC on port `7200`; see [../ipc/core-rio.md](../ipc/core-rio.md).
- **State path**: HTTP snapshot and SSE stream on port `7201`; see [unified-dcs-data-plane.md](unified-dcs-data-plane.md).
- **Authoritative Schemas**:
  - [Tool Request](../../contracts/tool-request.schema.json)
  - [Tool Response](../../contracts/tool-response.schema.json)
  - [Overlay Payload](../../contracts/overlay-payload.schema.json)
  - [Unified State](../../contracts/unified-state.schema.json)
  - [Stream Frame](../../contracts/stream-frame.schema.json)

### 3. Core-Produced State Is Authoritative

Rio must treat Core-produced state as authoritative for:

- unit normalization
- freshness and source epochs
- recipient identity and deduplication
- deterministic derived fields used for gating or blocked reasons

Rio must not:

- infer frequency units from magnitude
- recreate recipient-resolution rules from raw VAICOM data
- apply alternate freshness rules when Core already marks a source stale

When the stream emits `resync_required`, Rio must reload `GET /v1/state` and rebuild its local cache before resuming normal streaming behavior.

### 4. Forbidden Dependency Rules
In accordance with the repo's architecture dependency rules:
- **Rule**: "The AI Orchestrator (Rio) shall not invoke simulation APIs directly."
- **Enforcement**: Any addition of DCS-BIOS or VAICOM-related libraries to `kiki-rio/go.mod` is strictly forbidden.

### 5. No Patcher Dependencies
Rio must not depend on the patcher implementation, patcher state files, or any Windows elevation helpers.

- Rio may surface patch status that Core already publishes through the contract-defined surfaces.
- Rio may not import patcher modules, call patcher binaries directly, or reconstruct patch planning logic locally.

*Reasoning: patch application mutates the host installation and requires platform-specific recovery guarantees. That behavior belongs outside the orchestration layer.*

## Verification
The integrity of these boundaries can be verified by:
1. **Dependency Audit**: `rg -ni "dcs.?bios|vaicom|dcs lua" kiki-rio` should not reveal direct simulation integration code in Rio.
2. **Contract Validation**: Run `npm run validate:contracts` from the repository root to ensure the service adheres to the shared JSON schemas.
3. **State Consumption Audit**: Confirm Rio-side state clients consume [../../contracts/unified-state.schema.json](../../contracts/unified-state.schema.json) and [../../contracts/stream-frame.schema.json](../../contracts/stream-frame.schema.json) rather than recreating DCS-specific parsing logic.
