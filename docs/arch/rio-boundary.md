# Rio Boundary

This document defines the architectural boundaries and dependency rules for **Rio**.

## Kiki Rio v3 and its clients

The standalone Go v3 service accepts one local client over loopback. When
`-provider` is omitted, its CLI uses the deterministic provider, which returns
fixed PCM for development and verification. The standalone service supports
two live General Conversation routes. Setup and verification are documented
for [Grok Realtime Voice](../../kiki-rio/README.md#grok-realtime-voice) and the
[OpenAI personal route](../../kiki-rio/README.md#openai-personal-route).
The Go service also hosts [DCS and Fallon on a paired Rio host](../ipc/remote-client.md#dcs-and-fallon-on-a-paired-rio-host). The client selects the activity on the protected connection.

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

Rio selects the DCS activity and hosts Flight Training. Clients can display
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
- Rio is not allowed to bypass Core contracts or recreate simulation semantics inside `rio/`.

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

Captured traffic uses that same client/turn path for model history queries.
Rio's [radio consumer](../../rio/src/core/radio-context.ts) keeps only a bounded
live mirror, synchronizes it using Core's replay/monotonic anchors and selects
qualified relevant text for a submitted turn. Core remains the only history,
mission association and cursor authority. Rio never resolves uncertain audience
from newer cockpit data or treats captured text as heard audio, clearance or
moving-world state. Sync work is independent of the model query budget and
cannot cause speech. The [interaction model](../specs/interaction-model.md#relevant-captured-traffic)
owns behavior and the [IPC protocol](../ipc/core-rio.md#captured-radio-history-and-replay)
owns replay/coverage limits.

## Conversation and media providers

The [TypeScript conversation provider boundary](../../rio/src/conversation/provider.ts)
separates orchestration from provider wire payloads, authentication and media.
OpenAI serves the explicitly selected native client composition, and
deterministic adapters support offline tests.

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

Current deployments use the [Go Rio service](../../kiki-rio/README.md). The matrix below records
the retired TypeScript host and the semantics used by compatibility fixtures. The
[process composition source](../../rio/src/transport/native-source.ts) owns the
complete selector set and accepted combinations. Omitted mode preserves DCS;
General and Training require explicit selection and Kiki Frontend voice.

| Composition | Selectors | Rio resources | Retained consumers |
|-------------|-----------|---------------|--------------------|
| DCS / Kiki Integration voice | `RIO_CLOUD_SOURCE=kiki_integration` (default), `RIO_PROVIDER=grok` (default), `openai` or `deterministic` | PCM listener/output and Core control/state/audio | Local-runtime desktop and Windows Integration |
| DCS / Kiki Frontend voice | `RIO_CLOUD_SOURCE=kiki_frontend`, `RIO_PROVIDER=openai` or `deterministic` | Selected Unix/TCP gateway and Core control/state; no Integration PCM listener/output or Core audio socket | Rust/Tauri client; deterministic native adapter for offline verification |
| General / Kiki Frontend voice | `RIO_CONVERSATION_MODE=general`, `RIO_CLOUD_SOURCE=kiki_frontend`, `RIO_PROVIDER=openai` or `deterministic` | Selected Unix/TCP gateway, neutral policy, no tools or Core resources/token access | Same-Mac client and deterministic component fixtures; physical General qualification remains separate |
| Training / Kiki Frontend voice | `RIO_CONVERSATION_MODE=training`, `RIO_CLOUD_SOURCE=kiki_frontend`, `RIO_PROVIDER=openai` or test-only `deterministic` | Selected Unix/TCP gateway, Scenario Director context and role dialogue, persistent Realtime Flight Instructor, private advisory grading, and MLX-backed Role Voice Provider; no Core resources/token access | Same-Mac client; actual-peer fixtures and physical qualification have separate evidence |
| Offline text/tool simulation | Explicit simulation CLI | Core control/state; no client media listener | Device-free deterministic simulation |

Mode, source and provider names and combinations are validated before provider construction,
credential access, directory creation or endpoint allocation. Unsupported settings
fail startup explicitly with supported-route guidance; no fallback selects another
provider or composition. Missing Grok credentials retain local-only availability.
With Kiki Integration voice, Integration owns microphone capture, PTT and
physical playback on the Windows DCS PC. With OpenAI, Rio owns the provider
session, credential and conversation history. Core retains simulation authority.
With Kiki Frontend voice, a supported client acquires media ownership on explicit
Start. Passive DCS observation never takes over voice devices. The [current Windows setup guide](../getting-started.md#running-the-system) covers Go Rio startup.
Kiki Frontend voice ignores inherited `AUDIO_WS_PORT` and `CORE_AUDIO_WS_URL`, including
handshake discovery and reconnect. These historical TypeScript Frontend compositions used the native v2 contract.

```mermaid
flowchart LR
    A[Kiki Rust and Tauri client] <-->|Client control and media| R[Rio session service]
    R <-->|Rio-owned provider adapter| O[OpenAI Realtime]
    R <-->|Protected Core control and state| C[Core runtime]
    C <--> D[DCS adapters]
    C <--> W[Windows local speech and VR]
```

The diagram shows DCS Frontend voice ownership; General/Training omit the Core hop; Training arbitrates Flight Instructor and Role Voice Provider output through native playback. The first client hop carries the shared
[native v2 protocol](../ipc/native-client.md) over private Unix or explicitly selected
[TCP](../ipc/remote-client.md); the provider hop is direct
WebSocket from Node/TypeScript Rio. Native WebRTC remains a future alternative
when evidence requires it, not a worker implementation prerequisite. The Rust
desktop owns physical devices and is not a provider worker.
The [native v2 behavior spec](../specs/native-client-voice-session.md) owns Start,
End, PTT, ownership, playback, reconnect and observed action outcomes for
this TypeScript path.

The delivered first native target uses the Kiki desktop client, Rio and a separately
launched simulated Core on one Mac. The distributed DCS target leaves Core/DCS on Windows and puts Rio
and the Kiki desktop client on the Mac, using protected
existing Core control/state interfaces. Raw DCS relay, moving WorldModel to macOS,
and a general extension platform are unnecessary for this topology. Windows
Integration uses its own proof of provider and endpoint behavior.

Desktop client mode must attach to Rio without requiring local Core, binding its
ports, starting DCS services or supervising Rio implicitly. The existing desktop
local-runtime mode remains a separate composition; client shutdown closes only
its attachment and device resources, never remote Core/Rio processes. Mode changes
require ending the old operation and releasing its resources before new admission.
The [desktop module](../../desktop/README.md) selects client mode before local
Core preflight and RuntimeWiring; local-runtime mode retains its bootstrap.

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

Client, Rio, provider and Core synchronization health remain separately
observable. Client access selects one private Unix or TCP listener for the same
gateway/session. Unix uses filesystem trust; TCP is
plaintext, unauthenticated and restricted by operator configuration to trusted
loopback or explicit LAN opt-in. Provider authentication and Core peer
authorization remain separate. Future cross-host Core links require
explicit protection under the Core–Rio owner. Client contracts are registered in
[the contract registry](../../contracts/README.md); native-worker protocol design
is deferred until a demonstrated need selects that option.

The shared validated tool path, lifecycle owners, supported subset and retry limits are
specified in [Rio architecture](../../rio/architecture.md) and [Rio README](../../rio/README.md).
The explicit macOS simulation uses real Core validation and a simulated execution boundary.
It changes no canonical Core schemas and grants Rio no simulation authority.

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
wider VPN/Tailscale connectivity managed by the user. The Host owns training
state. The Scenario Director controls tower behavior and scenario transitions
from the finalized shared transcript. The Flight Instructor assesses privately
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

The Host separates scenario state, private learning evidence and measured
playback. It validates Director actions and allows only one current public
speaker. Canceling capture, replacing a turn or ending the operation revokes
late transcript, assessment, dialogue and synthesis effects. Clients carry
voice/control without owning training-state synchronization. The first drill is
abandoned on loss of a required dialogue/media connection and starts fresh
after explicit recovery. Private assessment failure marks evidence unavailable
without blocking tower behavior. Native and remote clients use the same single supported
v2 application protocol; mismatches fail without old-peer fallback.
The standalone Go v3 service also offers an explicit, Core-free
[Fallon Training route](../../kiki-rio/README.md#fallon-training) with its own
host-local operation and local tower voice. Its availability does not migrate
the desktop client or establish live or physical qualification.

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
