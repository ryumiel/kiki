# Rio Architecture

The accepted boundary and simulation decisions are recorded in
[ADR-021](../docs/adr/conversation-provider-and-core-simulation.md).

## Ownership and flow

Rio owns conversation policy, context selection, provider-call correlation and tool mapping.
Core owns authoritative state, units, recipient resolution, eligibility and execution.
Frontends request operations and display results; they do not acquire simulation authority.

`index.ts` composes `ConversationSession`, a selected `ConversationProvider`,
`RioCoordinator` and `CoreStateClient` only in DCS mode. Provider authentication and wire encoding stay in
adapters. `GrokProvider` wraps the existing xAI WebSocket implementation; the explicitly
selected `DeterministicProvider` is an offline test double. No routing or automatic provider
failover exists. Selection changes require session replacement or process restart.

Service resource selection follows the
[canonical deployment matrix](../docs/arch/rio-boundary.md#deployment-and-resource-matrix).
General native composition creates its private gateway without Core resources
or token loading. DCS native composition retains Core control/state connections; the coordinator receives an internal control-only option that also
fences discovered audio and reconnect. Legacy composition retains PCM and
fallback/SystemAgent handling. Invalid mode/source/provider combinations fail before allocation or
provider setup.

Source layout under `rio/src/`: `conversation/` (session, providers, tool mapping), `coordinator/`
(`RioCoordinator` as the Core WS client, plus the intent recognition, templates, slots, and grading
modules kept for the simulation harness), `core/` (`CoreStateClient`, the HTTP/SSE unified-state
subscription), `data/` (checklist and intent-definition loaders), `realtime/` (the xAI realtime
WebSocket client), `transport/` (the audio server, binary audio codec, and bind/token helpers),
`validation/` (tool request and response schema validation), and `contracts/`
(generated types and constants).

The DCS tool path is:

1. A complete provider proposal carries its provider call ID.
2. `conversation/tools.ts` validates the advertised arguments and maps the supported intent.
3. `RioCoordinator` validates the canonical request and assigns a separate Core trace ID.
4. Core validates the request against its world model and invokes its execution boundary.
5. Rio validates and correlates the Core response, then resolves the provider proposal with
   a tool result and an explicit continuation decision.

For checklist proposals, Rio advertises only an explicit named pilot action and validates its
strict action shape before it enters this sequence. It does not infer checklist completion from
telemetry, transport delivery, or a provider request; Core owns the checklist state and evidence
decision.

A sent request is never itself a success result. Transport timeout or loss after dispatch
produces an **unknown** outcome. No command is automatically replayed. Core response semantics
remain governed by [the contracts](../contracts/); simulation completion specifically means
an action recorded by the in-memory executor, not a DCS effect.

## Read-only query ownership

Detailed cockpit questions use `conversation/read-only-tools.ts` and
`core/context-query.ts`, independently of `RioCoordinator` action dispatch.
`ContextQueryClient` sends only to the configured authenticated Core endpoint and
validates bounded results against the canonical context schema. `ReadOnlyTurn`
captures one snapshot and owns the budget, deadlines and original-result cache
for all read-only families. Domain integrations extend the small tool mapping;
they share this turn object rather than adding another budget or continuation
owner. `ConversationSession` binds it to ordinary and native turn cancellation.
The snapshot callback must expose only synchronized version-1 context.
An optional synchronous domain qualifier runs before the first result settles in
the turn cache; duplicates return that qualified result without reevaluating
freshness. Transport, deadline and binding failures retain their original errors.
Turn context also replaces the advertised read-only tool list after discovery,
so a provider started before Core synchronization can acquire the tools on its
next submitted turn without treating a legacy peer as version 1.

Core interprets readings and retains observation/source qualification. Rio
chooses selectors and asks for clarification when search is ambiguous; it never
scales raw telemetry or infers system operation from a selected switch. Protocol,
bounds and local IPC measurement procedure are owned by
[Core–Rio IPC](../docs/ipc/core-rio.md#detailed-cockpit-reads).

### Captured radio consumer

[`core/radio-context.ts`](src/core/radio-context.ts) owns a disposable bounded
mirror and replay handoff over Core's existing context stream and authenticated
HTTP client. Core retains the only history ledger and cursor authority. The
consumer subscribes before syncing, drains pinned ascending replay and merges
live records above its watermark by record ID. Both snapshot and radio event
positions participate in gap detection. Connection, mission and Core-instance
changes revoke pending work; seat changes retain mission records and original
addressing. Buffer overflow or expired pages recover with explicit gaps.
HTTP-first binding changes withdraw obsolete compact eligibility before SSE
catches up: mission/Core replacements suspend the old replay fence, and newer
player revisions suppress old-pilot relevance without deleting mission history.
The consumer does not adopt a response binding as the current state snapshot.
The session also rejects history continuations whose HTTP response already
reveals a different player. Its existing context-rejection gate prevents a
later submission from reading the old compact section until the state stream
supplies a new binding, without deleting the mission mirror.

Each accepted page anchors capture age to Core's evaluation time and local
request-start time. New live events schedule coalesced synchronization, outside
the model's shared query budget. Compact selection reads only already anchored
records synchronously at submission, so it never waits for that transport.
The production DCS state reader appends the radio section separately from the
cockpit baseline, shared by ordinary and native conversations. General and
Training construct neither the consumer nor its HTTP client.

The [tool mapping](src/conversation/read-only-tools.ts) sends history lookups
through the same `ReadOnlyTurn` as cockpit reads. Radio qualification runs before
the original result is cached, preserving cancellation and sibling-domain
qualifiers. Known source loss adds last-recorded coverage without turning old
text into current clearance. There is no capture-triggered provider call,
speech or interruption. The [behavior owner](../docs/specs/interaction-model.md#relevant-captured-traffic)
defines relevance, audience and prompt bounds; the
[IPC owner](../docs/ipc/core-rio.md#captured-radio-history-and-replay) defines
sync timing, cursor and coverage semantics.

## Provider and media boundary

General reuses `ConversationSession`, the native gateway and the OpenAI or
deterministic native adapter. Process mode selects neutral policy and an empty
tool catalog, independently fencing proposals before domain dispatch. Native
operation/response identity, interruption epochs, deduplication and pending-result
retirement still govern rejected proposals, including late callbacks after End.
General allocates no Core coordinator, state cache, audio socket or token reader;
Core state cannot enter its conversation context. The
[General spec](../docs/specs/general-voice-chat.md) owns behavior, and the
[local IPC owner](../docs/ipc/native-client.md) owns authoritative v2 mode and
Core applicability. General component proof does not establish physical usability.

[The internal provider interface](src/conversation/provider.ts) covers configuration,
capabilities, health, context, turns, interruption, transcripts and complete tool proposals.
The proposal promise delivers the correlated result; `null` suppresses obsolete or duplicate
work. The adapter alone translates turn submission, interruption and result continuation into
provider response-create/cancel operations.

PCM transport is optional in the implemented provider interface. Grok consumes and produces
24 kHz PCM through `provider.pcm`. The optional identified native provider extension
requires operation binding and response retirement notifications alongside
operation-scoped input, response/item audio, cancellation and history reconciliation.
Binding follows setup and admission identity allocation. Normal retirement carries
the current operation/response IDs after generation, tool delivery and playback
complete. Observers and text/tool-only output metadata remain optional. The
deterministic adapter exercises that session boundary without
real audio or a client socket. Native transcript delivery is checked against
the client codec's 4,096-character wire bound before reaching observers. The
deterministic adapter is neither a desktop client implementation nor an OpenAI
provider adapter. The direct adapter reads an explicitly selected private
personal source on macOS; the original sign-in tool remains the refresh owner. Kiki
implements no native WebRTC stack. Provider credentials must not enter Core control
messages.

The optional PCM/native capabilities select internal provider media. Once a native
adapter is present, its operation binding and retirement methods are mandatory;
client wire behavior remains owned by the native-client contract.

The intended initial native profile is `gpt-realtime-2.1`, `marin`, English PTT (aviation policy in DCS, ordinary conversation in General),
represented in `conversation/policy.ts`. It does not alter Core schemas. The reported Airbridge
experiment established compatibility for its tested account/model/conditions. Kiki's
scoped live adapter and physical voice/tool evidence is recorded in the spec;
credential renewal, sustained reconnect reliability and broader entitlement remain
separate qualification work. OAuth feasibility is not a prerequisite for the
shipped native path.

## Lifecycle and recovery

### Observed mission and player fences

`core/state-client.ts` consumes the Core-issued context snapshot and ordered
`context_event` barriers, even while an older baseline fetch is in flight.
It clears invalidated cached projections immediately and rejects older-binding
telemetry/replay before those facts can reach a turn. `core/context.ts` implements
the shared mission/full-player comparisons; equal null missions grant no authority.
The [Core–Rio IPC owner](../docs/ipc/core-rio.md#observed-mission-context)
defines the wire contract and Core reducer transitions.

`ConversationSession` captures Binding alongside its baseline at submission and
passes it through proposal ownership to `RioCoordinator`. The coordinator puts
that captured expectation on version-1 requests and rechecks turn authority at
the actual socket send. Core still owns admission and the final queued dispatch
check; a Rio-side comparison alone cannot authorize an action.

Player-only changes retire obsolete cockpit-bearing responses, queued input,
continuations and unsent tools without replacing provider discussion. Grok uses
replaceable turn instructions; version-1 DCS OpenAI context also replaces verified
session instructions rather than appending transient cockpit system items to
history. Later prompts withdraw missing facts and qualify prior discussion as
historical. General/Training retain their existing context/history behavior.

Mission/generation changes cancel old work and reset provider history. Legacy
providers reconnect without submitting a replacement turn; native DCS operations
end and may be started again after synchronization. Retained sent outcomes remain
observable, with no automatic action/request replay. Older Core peers lacking
version-1 context retain the existing baseline/action path.

### Fixed navigation queries

Navigation read tools use the delivered `ReadOnlyTurn`/`ContextQueryClient` seam.
`conversation/read-only-tools.ts` maps model selectors to the existing Core
navigation query and qualifies the first result against the captured/current
reference revision and source health. The shared turn retains that qualified
outcome for duplicate call IDs and owns deadline/cancellation/budget behavior.
Core alone supplies coordinate normalization and true-bearing geometry; Rio keeps
unsupported source/point subsets and fixed planned-location meanings explicit.
See the [protocol owner](../docs/ipc/core-rio.md#fixed-references-and-relative-geometry).

### Compact cockpit context

`core/cockpit-context.ts` is a pure allowlist formatter over the existing unified
state and advisory capability mirror. The production DCS composition supplies a
state reader to the session, so text submission and nonempty PTT release render
the latest synchronized cache without an HTTP or provider query. Native DCS uses
the same reader at commit. General and Training do not read this DCS source.
The behavior and packing limits belong to the
[interaction model](../docs/specs/interaction-model.md#compact-cockpit-baseline).

Stream synchronization gates cached facts. Flight, cockpit and radio-addressing
families additionally use their independent source health; phase inference
requires both flight and cockpit inputs. Qualified fuel/IAS readings retain the
existing instrument-specific status allowlists. The generic heading input has no
verified magnetic reference and is withheld. Audio PTT is a reported indication,
with no inferred transmitter or recipient. Capability groups remain advisory;
action tools and Core validation are unchanged.

The same formatter includes a compact planned-reference mission summary only
with active version-1 association, known slot/coalition and healthy mission-text
source. It quotes bounded title/theatre labels, reports briefing/details
availability and keeps author text out of the baseline. Missing or omitted
labels differ from unavailable authorization. Mission text and labels are data;
they cannot establish objective completion or current radio tuning. Detailed
mission reads use the shared bounded query path and retain canceled-turn
ownership in addition to mission Binding and reference-revision checks. The
[mission IPC owner](../docs/ipc/core-rio.md#mission-reference-queries) owns page
bounds and reference continuity; source/callback limits remain explicit.

`conversation/mission-query.ts` defines the mission tool/parser and domain result
qualification. `read-only-tools.ts` registers it alongside cockpit queries;
both use the same `ReadOnlyTurn` and configured `ContextQueryClient`. Production
and simulation compositions supply the mission qualifier with the latest
synchronized snapshot. It withdraws a delayed changed-reference or lost-source
result before the shared cache settles its first completion. Duplicate calls
reuse that settled result without refreshing qualification. The built-in
cockpit qualifier and native/legacy canceled-turn ownership remain in force.

The session caches telemetry without changing an active response. Legacy PTT
retains its channel metadata but captures its baseline at release. The Grok
adapter caches next-turn instructions; a queued text/audio submission owns the
captured instructions, installed immediately before its item/commit and response
creation. Older tool continuations keep the previous instructions. Interrupted
queue entries lose their context with the input. Native response and retirement
ownership remain unchanged.

This section describes the implemented Rio session, native gateway and provider
boundary. The direct adapter has local fake verification and a passed bounded
live exchange; the desktop has offline actual-peer verification and a scoped
physical journey with simulated Core. The [spec qualification record](../docs/specs/native-client-voice-session.md#qualification-record-2026-10-05)
owns the evidence and broader limits.

| Lifecycle | Authority and terminal behavior |
|-----------|----------------------------------|
| Logical conversation | `ConversationSession`; replacement detaches the old provider and settles pending delivery without replay |
| Provider connection | Adapter; Grok retains its backoff/fatal-error policy, native test double uses explicit recovery |
| PTT utterance | `ConversationSession`; first press wins, release submits one nonempty PCM turn (or native PTT turn), 20 s deadline aborts unsubmitted input and notifies the composition to release fallback ownership and publish idle |
| Response | Adapter; interruption suppresses subsequent output and disables continuation for already pending tool results; wire cancellation is capability-specific |
| Tool invocation | Shared session; one dispatch per provider call ID, with a separate Core trace ID |
| Execution outcome | Core; speech interruption does not cancel or undo a dispatched action |
| State cache | `CoreStateClient`; every stream connection and resync request fetches a new authoritative snapshot |

The native session admits one explicitly ready operation after provider configuration
and connection acknowledgement. Start joins pending work or returns the active ID;
End revokes authority before cleanup. A pending Start initiates adapter disconnect
without waiting for connect to settle; late allocation receives a second disconnect,
and Start remains quarantined until both are confirmed. Setup and cleanup retain
10 s and 5 s caller bounds. Input discard, response cancellation and history
reconciliation retain the Start fence until the underlying work settles, even
after a caller deadline. Failed confirmation keeps the source quarantined.
Native input uses monotonic utterance IDs, contiguous profile frames, a
480,000-sample cap and a 20 s held deadline. Invalid current input is discarded
without commit.
Identified response audio maps to one provider item/content timeline, with a
1,440,000-sample cap, 30 s generation deadline and 5 s playback progress deadline.
The session installs cached context at Start and immediately before an accepted
nonempty native commit. Only that commit or an earned tool-result continuation can
admit a response. Provider generation completion, exact audio-final count, and
client audible completion are separate transitions; tool-only and text-only
responses need no output identity. For audio, the adapter validates the completed
response's item/content identity and audio-final count before reporting generation
completion. The session retains that expected output while the adapter paces frames;
only real frames create a client output identity. The observer receives identified output completion
after accepted frames. Optional observers receive identified input abort, output
abort and operation ended facts after the relevant authority is revoked. The
identified native input-abort entry rejects stale operation or utterance IDs.
The session signals normal response retirement only after generation, tool
delivery and any actual client playback finish; the adapter then sends one
continuation for earned tool results. Cancellation and End revoke that path.
The native gateway consumes the identified observer facts; observer failure cannot
block discard, response retirement or disconnect. The playback timer runs only
for received unplayed samples.
Interruption uses the conservative played cursor for provider reconciliation.
The adapter also checks audio identities learned during cancellation and in its
terminal response. A trustworthy single item can be truncated to zero before
any frame reaches the client; ambiguous history closes the operation. Failed
cancellation or reconciliation and provider loss end the operation.

Native tools use the same validated intent and Core coordinator path. Session
reservations count against the profile's 128-outcome capacity before dispatch;
the coordinator rechecks authority at the actual send and acknowledges its trace.
Both runtime dispatch wrappers preserve the session's optional authority and trace
hooks when passing a request to the coordinator. Readiness loss revokes authority
before cancellation or queued sends.
Already sent Core results remain observable after End while obsolete provider
delivery is canceled. Settled records expire after 60 s without keeping Rio alive
on their own. In-flight reservations
are internal, and neither End nor a missing snapshot implies Core cancellation.

A replacement session ignores callbacks retained by the previous provider. Adapters must also
reject events from previous transport generations; Grok checks socket generations and retired
response IDs. Grok serializes continuation until the proposing response and all outstanding tool results
finish. PTT interruption waits for response termination before another response-create; a
missing `response.done` at the 30 s response deadline recycles the provider connection and
discards the pending utterance. Grok advertises local suppression, sends no `response.cancel`,
and queues the next turn until `response.done`. Each response.create, including a tool
continuation, receives a request token before submission. Accepted provider response IDs
bind media and generation callbacks to that token; missing and stale IDs do not mutate
output. The generation terminal is delivered before starting a queued response, while
aggregate busy/idle remains provider-processing status. Interruption captures the prior
output cutoff once per input identity, suppresses old provider events and retires queued
Core speech through that cutoff. Native playback interruption belongs to the native adapter.
Abandoning a partial PCM utterance (deadline, capture disconnect or Core disconnect)
uses the distinct provider input-abort operation. Grok cannot clear its input buffer,
so it recycles the connection and rejects new input until reconnection; no abandoned
audio is replayed. A replacement audio start on the owning socket first abandons
its old input; a rejected replacement cannot retain that ownership. Other sockets
cannot cancel that input. Replacement during Grok recovery requires a fresh PTT
after reconnection. Superseding a queued PCM commit uses the same recovery. Empty
PCM release stays idle rather than publishing processing. Response completion
keeps processing status while tool results are pending or the adapter starts a
queued turn. Successful nonempty release transitions directly from listening to
processing; input cancellation or empty release returns idle. A Grok protocol
error recycles the connection and discards queued work because its failed response
may not be safely correlated.

Telemetry updates are cached locally for the next turn. Provider instructions
are updated at PTT or text-turn boundaries, rather than on each telemetry frame.

A completed tool can still return an executed result after interruption, but
cannot start a new spoken continuation for the interrupted turn. Provider disconnect or shutdown
settles pending deliveries even when no UI consumes events. PCM with no trustworthy
audio-final aborts its exact owner as incomplete; a completed response with no PCM seals
an empty output. Submission, Core final receipt and drain remain distinct from provider
generation completion; see [audio lifecycle](../docs/arch/audio-and-ptt.md).
The legacy PCM batcher also owns bounded initial prebuffering and its startup timer;
configuration and timing semantics live in that same audio lifecycle document.
Native playback stays with the native adapter.

Duplicate suppression is in-memory and bounded: 1,024 provider call IDs per logical provider
attachment, and 32 pending tools. At the call-ID limit the session closes instead of evicting
IDs and allowing replay. It reports a terminal health reason directly to the composition,
which tells the operator to restart Rio even when the provider has no fatal status.
Replacement starts a new scope; it is not cross-restart idempotency.
The Grok wire adapter also suppresses duplicate call events and bounds retired response IDs
at 128 before requiring a fresh connection. Its call-ID capacity shutdown reports a fatal
health transition requiring Rio restart, closes the socket, and discards pending deliveries
without automatic reconnect. Reconnect never replays an uncertain command.

Core requests time out after 10 s (500 ms in the fault-injection CLI); the conversation also
has an independent 10 s delivery deadline. Late Core results have no pending correlation and
are ignored. The control client waits for a compatible handshake and authenticated health ACK,
sends health probes every 5 s and terminates after 15 s without an ACK. Explicitly supplied IPC
tokens are retained across reconnects; only the file-discovery path reloads them.

Snapshot reads have a 5 s timeout and a 4 MiB limit. Resync buffers at most 512 frames;
unfinished SSE text is limited to 1 MiB. Snapshot callbacks are guarded against session
replacement. Tools stay blocked until both authenticated control and state synchronization
are ready. The SSE replay cursor advances only after buffered frames are applied
(or their persistent state is covered by the snapshot), so failed synchronization
does not acknowledge undelivered transient events. Source freshness and recipient
gating remain Core decisions.

## Intended Rio-owned Realtime transition

This section describes the implemented native composition under
[ADR-021](../docs/adr/conversation-provider-and-core-simulation.md). The Rio
session/provider, bounded outcome seam, private Unix gateway and direct adapter
are implemented. The [qualification record](../docs/specs/native-client-voice-session.md#qualification-record-2026-10-05)
records the scoped first-Mac journey and its broader device/provider limits.
Cross-module topology belongs to
[Rio boundary](../docs/arch/rio-boundary.md), and observable lifecycle requirements
belong to the [native-client spec](../docs/specs/native-client-voice-session.md).
Kiki's existing Rust/Tauri desktop is the first client. Its Rust client layer owns
devices, PTT, media transport and playback reporting; the frontend owns session
controls and presentation. Desktop client mode must attach to Rio without starting
a local Core/runtime or competing Rio supervisor. Its composition is owned by
[the desktop module](../desktop/README.md); no Airbridge change is required.

### Minimal native composition

Keep one Node/TypeScript service. `index.ts` composes the existing conversation,
provider and Core clients with one selected Unix or TCP client endpoint. The
[remote guide](../docs/ipc/remote-client.md) owns TCP setup/access; both listeners
feed the same gateway/session and are never active together in one Rio process.
Use ordinary
modules and explicit cleanup; do not introduce a plugin framework, service mesh,
actor framework or generalized session registry for one controller.

The [local client protocol](../docs/ipc/native-client.md),
[message schema](../contracts/native-client.schema.json) and
[profile](../contracts/native-client-v2.json) define the selected same-Mac boundary.
Production defaults to DCS and supports explicitly selected native General.
Dedicated v2 hello admission binds Rio mode before devices or operations; status
retains that mode and Core applicability. See the
[IPC owner](../docs/ipc/native-client.md#conversation-mode-reporting) for mismatch,
loss and reconnect semantics. The
[desktop client](../desktop/README.md#rio-client-mode) presents Rio's authoritative
mode, applicable Core-action readiness and explicit recovery. Desktop protocol
peer fixtures establish this consumer behavior; joined General integration and
physical qualification remain separate.
A private Unix socket or explicitly selected plaintext TCP stream carries the
same ordered JSON control and short base64 PCM frames. Unix trust does not apply
to TCP; the configured destination is not authenticated.
The connection is the input/output owner. Fixed protocol/audio version replaces
generic capability negotiation. Bounded queues with reserved control handling
replace separate media tickets and socket-pair management. Legacy ingress stays
unchanged and is selected instead of the native source, never concurrently.

### Provider adapter

Use direct WebSocket as the first OpenAI transport, reusing the current `ws`
dependency and 24 kHz mono PCM16 seam, matching the
[audio profile](../contracts/native-client-v2.json). The bounded live exchange is
recorded separately in the spec; transport choice alone is not a compatibility
claim. The adapter owns configuration acknowledgement, explicit PTT commit,
response creation/cancellation and output-to-provider-item mapping. Keep the
existing validated tool path and supported subset. Provider wire events and
credentials remain private to the adapter.

The [OpenAI adapter](src/conversation/openai.ts) reconciles an identified
response after local cancellation even when provider generation finishes
naturally before cancellation is acknowledged. Its private
[retirement progression](src/conversation/openai-retirement.ts) owns the reserved
attachment, operation and response, one sealed terminal audio history, cancellation
receipts and stage-bound effects. The adapter retains wire decoding, WebSocket
writes, clocks, promises, paced PCM and resource cleanup. Synchronous session
callbacks keep their existing authority checks; already admitted tool results and
paced frames cannot regain delivery authority after local retirement.

Cancellation, terminal observation and reliable history are separate facts. A
cancel effect waits for one validated matching terminal. Its completion either
starts zero-sample truncation for unheard audio or returns pending history so the
session can supply the desktop's conservative played cursor through the existing
reconciliation call. The desktop stops the actual sink before reporting that
cursor; queued or delivered samples are only bounds, not playback evidence.
The session snapshots either active partial playback or its retained exact
client-completed cursor before revocation. That retained cursor belongs to the
current response and is reset when another response starts; it is still reconciled
when playback completion precedes the provider terminal. The session's retirement
fence prevents a successor input lease until the history acknowledgement succeeds.
Each asynchronous completion must match its exact
attachment, operation, response, effect identity and stage. Repeated or conflicting
current terminals and later incompatible audio identities close the attachment;
they cannot replace the sealed history while truncation is pending. End revokes
session input, output and tool authority synchronously, then gives required
retirement work its bounded opportunity on the old attachment before disconnect.
Fresh Start requires input discard, response/history retirement and that exact
owned cleanup to confirm; failed or timed-out confirmation remains quarantined
through late success. Pending-connect cancellation retains immediate disconnect
and late-allocation cleanup. The [native-client IPC guide](../docs/ipc/native-client.md)
owns the closure and quarantine rules. Attachment replacement revokes pending
adapter effects and their resources.

Each wire cancellation carries an adapter-private request identity. The adapter
tolerates one schema-valid `response_cancel_not_active` error of type
`invalid_request_error` only when it correlates to that request on the same
attachment. Retained request evidence is limited to 64 entries and expires after
the existing one-second acknowledgement bound; replacement clears it. This error
never acknowledges terminal or history effects, extends their deadlines, or
restores generation or retired speech. Missing acknowledgements and the pending
history handoff are bounded; ambiguous history fails closed. The
[adapter fixtures](src/conversation/openai.test.ts) and
[retirement tests](src/conversation/openai-retirement.test.ts) cover these stages
independently of physical qualification.

Native WebRTC remains an alternative if a demonstrated compatibility or media
requirement justifies it. Do not build a worker, worker IPC, native library wrapper
or two production transports in advance. Any later worker must remain headless
and satisfy operation cleanup and downstream playback accounting.

### Session and bounded outcomes

`ConversationSession` and the optional native provider extension carry operation and
response identities. The session checks both before dispatch, and the coordinator
rechecks authority at the Core send boundary, including queued proposals after End
or interruption. A committed turn retains its initial or earned continuation grant
while provider response identity is pending; another press cannot replace its authority.
The 30 s pending-identity deadline closes an unidentified operation separately from
the identified response's 30 s generation deadline. Readiness loss during this
pending interval also closes the operation before a fresh Start. The session reserves
bounded outcome capacity before dispatch and
uses the existing Core correlation timeout. Its in-memory map retains actually
observed results independently of provider delivery; there is no event log,
persistence or generalized query engine.

The client socket owns one operation; an utterance ID is its input lease. End,
loss and expiry revoke authority synchronously, then clean up provider resources.
No callback from an old operation/response can dispatch, resume speech or release
new input. Already-dispatched actions can finish and update the map after End.
The profile owns wire limits. The Rio runtime budgets are recorded in
[local client IPC](../docs/ipc/native-client.md); gateway and device consumers
implement finite scheduling and queue budgets with owner tests.

Legacy output routes to Core. Native source mode routes transcripts, status and
identified output to the client instead. Core remains the authoritative action and
state service; clients cannot submit arbitrary tools or radio-routing claims.
Static source selection preserves the Windows local fast lane and healthy existing
Grok deployments, without provider failover or duplicated headset output.

### Credentials and qualification

Rio owns authorized credential access and operation-local temporary credentials.
For the existing personal route, the original sign-in tool remains the account
sign-in/refresh owner; Rio must not race it by persisting rotated OAuth refresh
credentials. Missing/expired/revoked source credentials produce explicit setup
recovery. No provider secret enters client messages, Core messages, URLs or logs.

The [runbook](README.md#personal-route-credential-recipe) records the selected
source-to-temporary-credential and WebSocket connect recipe, expiry and recovery.
The direct adapter now reads the explicit private source at Start, mints a temporary
client secret and owns the provider WebSocket, response history and paced audio
queue. It closes the operation when setup, provider loss or history reconciliation
cannot be confirmed. Local fake fixtures cover configuration, audio, tool/result
continuation, interruption and close through that adapter.
Device and live-provider evidence remain separate from offline contract tests.

## Coverage and qualification

The supported tool subset and commands live in [README.md](README.md).
The [simulation control-loop harness](tests/sim/control-loop.ts) starts separate macOS Core
and Rio processes, authenticates with fixture tokens, and injects delayed results and
connection loss. It also verifies raw duplicate traces, incompatible versions, stale state,
Core rejection and resynchronization. The simulated runtime admits one control peer and
starts no Rio supervisor, so this deployment has one explicit conversation owner.

These checks establish offline macOS process/protocol behavior only. They do not establish
Windows/DCS execution, LAN/firewall behavior, real-network security performance, live Grok,
live OpenAI, the intended Kiki desktop client mode, microphone/playback or VR qualification.

The [offline native-client runner](README.md#offline-native-client-qualification)
also exercises the production Rust worker, native Rio gateway/session/coordinator,
authenticated Core simulation and production source selection. It proves a
software client boundary. The [spec qualification record](../docs/specs/native-client-voice-session.md#qualification-record-2026-10-05)
separately records the passed bounded live exchange and scoped built-in-device
journey with simulated Core, plus broader qualification limits.
