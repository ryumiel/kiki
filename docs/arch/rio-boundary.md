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
publishes its verified Core. Rio owns the Fallon lesson across voice device changes.

For [Character playback](../ipc/rio-voice-v3.md#character-audio-and-video),
Rio authorizes the selected voice client and connects to an operator-configured
Character Service. Rio relays signaling and supplies the response to render.
The service owns rendering and sends synchronized media directly to that
Frontend. The Frontend owns playback observations. Rio uses those observations
to correct conversation history when playback stops.

The deterministic standalone route owns its lifetime independently of its
voice attachments. Its [local lifecycle channel](../ipc/rio-local-lifecycle.md)
serves the host OS account. The macOS Frontend can select the standalone
service with an [explicit v3 loopback endpoint](../ipc/remote-client.md#run-v3-on-one-mac).
The [v3 lifecycle](../ipc/rio-voice-v3.md#provider-and-client-migration-requirements)
defines End, detachment and recovery for that connection. Managed attachment and
shared-session membership follow the [shared voice contract](../ipc/rio-voice-v3.md).

In the shared-service design, Frontend is the general client and Integration
is the specialized Windows DCS/VR client. Each owns its UI, devices and local
settings. Rio owns [General configuration](#general-configuration). Core supplies DCS readings and executes DCS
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
atomically withdraw stale facts and fence unsent actions. Integration interprets
the binding and publishes an opaque scope, observation stamps and a transition.
Rio checks the authenticated owner, publication and scope before admitting a
turn. Seat changes and mission changes both advance the transition revision.
Rio fences stale work using those identifiers without interpreting simulator
fields. A validity update alone does not create a new context. General
and Training need no simulator binding.

Fixed navigation uses the same [read-only query ownership](../ipc/core-rio.md#fixed-references-and-relative-geometry).
Core admits source publications, normalizes fixed-reference meaning and computes
horizontal true geometry from explicit inputs. Integration relays qualified
navigation results. Rio checks the published observation tokens before
accepting a result and never computes missing positions.

## Read-only context

Detailed cockpit lookup follows the
[read-only context protocol](../ipc/core-rio.md#detailed-cockpit-reads). Core owns
catalog interpretation, physical units, source qualification and atomic
observation identity. Integration projects that evidence into scoped
publications. Rio admits calls against the selected publication and retires
dependent output when its evidence expires.

Core owns radio history, mission association, cursor authority and coverage.
Rio requests radio history through Integration’s published tool. The
[interaction model](../specs/interaction-model.md#relevant-captured-traffic)
owns pilot-visible behavior and the [IPC protocol](../ipc/core-rio.md#captured-radio-history-and-replay)
owns replay and coverage limits.

## External Markdown memory

Rio reads explicit preferences from [General configuration](#general-configuration).
Neither a Markdown source nor a cached preference snapshot can override
that record. Rio rejects General definitions containing preference tokens
or instructions. See [retired preference storage](../tools/kiki-cli-memory.md)
for how existing files are handled.

### Activity Instruction ownership

The [Activity Instruction rules](../specs/rio-memory-sources.md#activity-instructions)
add role guidance at request assembly. Existing
[General registration](../ipc/rio-voice-v3.md) still requires empty
instructions. The Frontend continues to publish bindings and the output
profile. Rio's internal General definition selects its documents and roles.
General registration stays unchanged. Integration publishes optional DCS
references through the [shared relay](../ipc/rio-voice-v3.md#dcs-core-relay).

| Decision | Owner and boundary |
| --- | --- |
| Admit a source | The operator explicitly allows a Git Secondary. Rio excludes the designated source ID and document path from ordinary Memory lookup. Other registrations retain their own grants. |
| Select and load | The authorized Activity definition supplies source ID, path, role and replacement point. Rio validates the complete pinned set or refuses entry. Training owns lesson and evaluator policy. |
| Assemble a request | Rio preserves common policy and the admitted definition, adds only the role's guidance in declared order and keeps Activity context, observations and ordinary references as data. Provider adapters preserve that separation on continuations. |
| Authorize an effect | Rio still checks the current user request, Activity and capabilities. Guidance can shape style and teaching. It cannot select Activities, grant access, expose or run tools, authorize Memory changes or Git transfers, finalize grades or advance stages. |
| Retire a scope | Rio stops pending delivery and uses the existing termination path on withdrawal. Ending DCS discards its condition watches and unspoken alerts. Timers retain their own lifetime. Activity end alone does not end a mission or Rio voice job. |

## Conversation and media providers

Voice setup establishes provider transport and audio settings with empty
instructions and offers. Rio can accept connections and activity definitions
before a verified client supplies a definition. Frontend authors the General
definition and binds its tools to Rio primitives. For registered activities, the selected module
supplies the instruction text, definition revision, and catalog.
The service adds authorized context as data and checks the captured publication
again before execution. OpenAI encodes the definition on its response request.
Grok installs the same definition before committing audio and before a tool
continuation. A continuation keeps the admitted instructions and only the
offers authorized at that stage.

| Policy | Owner and source |
| --- | --- |
| Registered instructions and capabilities | The [client activity owner](../../kiki-rio/internal/voice/client_activity.go) or the [Integration publication](../../crates/kiki-runtime/src/application/integration/activity.rs) supplies the definition and catalog. |
| General conversation and application tools | The [native Frontend](../../crates/kiki-desktop/src/client_base_definition.rs) publishes tool bindings and the output profile with empty instructions. Rio validates primitive bindings and captures the admitted revision. |
| Flight notes | The [Integration module](../../crates/kiki-runtime/src/application/integration/verified_core_relay.rs) owns operation-scoped policy and retained notes. Rio schedules scoped notices. |
| Mission reminders | [Rio](../../kiki-rio/internal/voice/mission_timers.go) owns the deadline, cancellation and pending speech. Integration authorizes start and cancel through the verified Core write gate. |
| Training composition | The [Rio Training Activity](../../kiki-rio/internal/voice/training_activity.go) owns role inputs, scene and progression. Rio runs model tasks, speech synthesis and playback receipt validation. |
| Provider encoding and settlement | The OpenAI and Grok codecs own event shape, correlation and history edits. The client activity model task forwards correlated argument deltas only for opted-in public output. Rio owns cancellation and settles already dispatched effects under their original authority. |
| Response and playback | Rio queues output completion when the provider terminal and audio part completion agree. The attachment retains delivery state through playback so an interruption can correct history at the confirmed offset. The [response and delivery transitions](../../kiki-rio/internal/voice/response_progress.go) run in the existing service loop. |

Paired and supervised Integration use the same verified relay. Rio binds
the conversation, publication and call identities before dispatch. It settles
late or uncertain effects using the original identities. The owner installs
its catalog. [Rio](../../kiki-rio/internal/voice/conditional_alert.go)
binds condition tools to the active voice operation and selected DCS
Activity. It checks action authority at invocation and passes each applied
World Model update to the [evaluator](../../kiki-rio/internal/conditions/conditions.go).
Integration retains delivery of flight note notices.
See the [protected relay contract](../ipc/rio-voice-v3.md#dcs-core-relay).

The [provider input type](../../kiki-rio/internal/interaction/definition.go)
carries the admitted revision inside Rio. The adapters encode instructions and
offers for the provider and use the admitted route for proposal correlation.
Core remains the authority for execution and observation validity. Rio captures General settings independently of the tool definition.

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

## General configuration

The [ownership decision](../adr/general-configuration-ownership.md) and
[behavior spec](../specs/shared-rio-conversation.md#general-response-detail)
define the record and precedence. The [editing protocol](../ipc/rio-voice-v3.md#shared-general-settings)
defines access and reconciliation. The [pairing host](../../kiki-rio/internal/pairing/general.go)
initializes the record in the private profile database before accepting
connections. A single transaction compares and replaces it under the
enrollment lock. A possible commit failure forces a reopen before reuse.
The voice service serializes requests with input grants.

Rio captures an immutable settings record alongside
the route, definition and device bindings when it grants input. Retain it
through transcription, provider retries and tool follow-ups until completion
or cancellation. A later save cannot alter an open turn. Keep mutable
settings out of reusable session instructions. Supply them once in the
effective instructions for each model call using that turn's snapshot.
Grok's turn-specific session updates must use this snapshot through the
continuation and replace it for the next turn.

### Tool selection and execution

The conversational model interprets the speaker's actual request and
eligible context, then proposes a tool and arguments. Profile and persona
guide personalization only. They cannot request or approve a call. Rio
uses no second intent inference, language-specific phrase list or keyword
gate.

Before each read, mutation or continuation, Rio checks the current
registration and admitted offers, permissions, session and Activity
bindings, arguments and bounds, target state, replay and any required
confirmation. Core and Activity owners retain their domain checks.
The [General dispatcher](../../kiki-rio/internal/voice/conversation_tools.go)
consumes a turn's single offer before [executing a primitive](../../kiki-rio/internal/voice/base_primitives.go).
A later response may use its result but cannot repeat the execution.
These checks establish whether a proposed operation can run. A valid,
authorized proposal can still misinterpret the speaker. Evaluate model
behavior separately from deterministic execution checks.

For a registered General timer, Rio carries the preceding successful
start ID into the next committed input only when cancellation is offered
and the speaker, author, Activity revision and live operation still match.
The model must clarify an ambiguous reference. Dispatch requires an
explicit ID that still exists in the operation, even if a timer expired
after the offer. Rio never substitutes another timer.

Use the [multilingual evaluation cases](../specs/shared-rio-conversation.md)
to score interpretation. The following controlled tests in
[voice](../../kiki-rio/internal/voice/) exercise the execution boundary.
OpenAI supplies completed calls and Grok can supply arguments separately.
Both must settle the admitted response before execution.

The [call registry](../../kiki-rio/internal/calls/calls.go) belongs to one
Rio operation. It matches a generation and the model's response, item and
call IDs to one Rio call. A later request can reuse a native ID for a read
without redirecting a late result. The operation still rejects replayed
effects. [Call progress](../../kiki-rio/internal/calls/progress.go) tracks
deferred and dispatched work. Target handlers check the original publication,
catalog and authority before execution.

| Entry point | Execution checks and dispatch tests |
| --- | --- |
| Realtime proposal and continuation | Match the offer, revision, response and call ID. Only an owned read may reuse a cached result. See `TestGenericInteractionDefinitionAcrossAdapters`, `TestLocalTimerReplayAcrossResponses` and `TestDCSGrokToolContinuation`. |
| General status, Activity list, selection and end | Check speaker and author lifetime, primitive binding, Activity access and selection revision for changes. See `TestBaseDefinitionCapturesRevisionAcrossRealtimeAdapters` and `TestGeneralActivityMutationUsesInputGrantRevision`. |
| Elapsed timers and device clock | Validate duration, operation ID ownership and the capturing device publication. See `TestGeneralContextualCancellationAcrossRealtimeAdapters`, `TestTimerDispatchChecksCurrentAuthorityAndTarget` and `TestGeneralClockRejectsPublicationReplacedWhileHeld`. |
| End conversation and saved programs | Require the current terminal identity or a bound program offer with its required confirmation. See `TestPersonalSetupVoiceEndRetiresOnlyCurrentConversation` and `TestSavedProgramProtectedVoiceConfirmation`. |
| Local conditions and notes | Apply the operation's domain policy against current observations. See `TestConditionalAlertVoicePath` and `TestFlightNoteQuietAtProviderBoundary`. |
| Memory search, list and read | Recheck source grants, match version, turn budget and delivery scope. See `TestMemoryRealtime`, `TestMemoryDuplicateCall` and `TestMemoryWithdrawalBeforeProviderDispatch`. |
| Conversational Feedback | Bind the change to the admitted request and verified Primary. See `TestSharedMemoryRequests`, `TestRecordAndSyncPrimary` and `TestMixedMemoryFailure`. |
| Core, Module and device forwarding | Match catalog, publication, target, action permission and observation scope. See `TestOwnedDCSUsesCoreCatalogAndCallsOnce`, `TestSharedRelayForwardsStructuredSelectors`, `TestPublishedDeviceReadAtRealtimeBoundary` and `TestSharedDCSFollowupRejectsUnpublishedToolsAndDeviceReads`. |
| [Client Activity](../../kiki-rio/internal/voice/client_activity.go) and deterministic adapter | Require a scoped read, current owner, incarnation, arguments and writer claim. See `TestClientActivityRealtimeAdapters`, `TestClientActivityRevocationFencesQueuedCapabilityAtWriter` and `TestDeterministicActivityOwnsItsPendingInvocation`. |
| Explicit private tasks | Keep owner requests on their own authority path. Bind module reads to the Activity and private model results to the requesting session. See `TestClientActivityPrivateDispatch` and `TestSessionPrivateTaskCancelAtDispatchClaim`. |

### Model input by route

| Path | Instruction and tool ownership |
| --- | --- |
| Registered General | The native author registers aliases, tool descriptions and output profile. Rio supplies the General role, language, routing, profile, persona and detail policy once. Omit native prompt copies, hard-coded Brief and Git preference fragments. |
| General fallback where already permitted | Rio uses the same composer and captured record, skipping legacy Start preferences and the old fallback default. Retain only tools allowed by that route. Realtime still requires registration. |
| Activity | The provider owns its specific prompts and format. Rio applies the captured detail policy only where the format allows. Never inject a second General role or replace Activity prompts. |

The [Activity and Capability decision](../adr/activity-capability-and-client-boundaries.md)
keeps one definition author and separate media, Activity and dispatch
grants. Editing alone confers none of these grants or the author's admission
facts. Restore re-registers tools under the existing checks. Saving neither
replaces a definition nor extends a retired binding. The
[external memory decision](../adr/external-markdown-memory-authority.md)
continues to govern its own sources.

## Isolated Realtime results

Private Tasks and Activity decisions share the
[isolated response reader](../../kiki-rio/internal/voice/private_text_task.go).
Accept one completed response for the current request with exactly one
designated function. It can also contain one completed assistant text
message with a different item ID. Its final `content` array may be empty.
Reject an omitted or null array and validate every part present.
Track the two items independently when
their events interleave. Discard the message, including its text deltas.
Only function argument deltas can reach an enabled preview. The terminal
function arguments must agree with the preview and pass the caller’s
existing limits, validation and authorization checks. Reject missing or
duplicate functions, conflicting identities and incomplete results.

## Independent text turns

The [service text interface](../../kiki-rio/README.md#independent-text-turns)
runs one inference for a text input. Conversational intent stays with
the voice provider. For [Supporting Tasks](../specs/rio-memory-sources.md#supporting-tasks),
the conversation model selects grounded evidence. The worker compares
a batch with relevant pinned Markdown in one request per snapshot.
The worker sends fixed instructions and a JSON input containing the selected
evidence and pinned documents. It offers only `propose_changes` and omits
conversation history.

The general text interface accepts instructions, up to 16 eligible prior
user or assistant messages (including any pending clarification), and the
current input.
The combined messages fit in 32 KiB. Each text field is limited to 16,000
UTF-8 bytes. Private Task and Activity results stay on their own paths.

A caller may offer one function with an argument validator. The response
is plain text or a single proposal. Rio checks the original binding through
the caller's validity check before sending and before returning a result.
The caller must still check current state, authority, confirmation and
duplicate execution atomically at dispatch. Only the matching call ID
can carry one approved result into a tool-free continuation. The caller
owns settlement and any decision to retain a public exchange. This path
does not publish events, change playback or grant Memory writes.

## Feedback boundary

Under the [Feedback ownership decision](../adr/feedback-outbox-ownership.md),
Rio records an explicit request through the
[Primary change path](../specs/rio-memory-sources.md#explicit-changes-across-activities).

## Rio Memory boundary

Rio owns [Memory lookup and revision selection](../specs/rio-memory-sources.md).
The [current registry](../../kiki-rio/README.md#read-only-markdown-sources)
binds both roles to whole repositories and explicit local branches.
The [registration package](../../kiki-rio/internal/sources/registry.go)
checks configuration for startup, reload and host commands without opening
the repositories. Reads and writes share a `SourceRef` whose grant expires
when the registry is replaced. The [Memory package](../../kiki-rio/internal/memory/sources.go)
binds checkouts, recovers local changes and pins local commits. On reload,
it retains baselines only for matching registrations and checkouts.
The [host command](../../kiki-rio/internal/sources/manage.go)
serializes configuration replacement with explicit Secondary file changes.
The service reloads registry replacements outside the voice event loop.
No Module, Core transport or preference reader registers a source.
Rio reports overlapping material at registration. Each lookup uses the
selected source's own grant. A disabled registration has no authority over
another source. Retained answers keep their original source dependencies.

[Primary recovery](../../kiki-rio/internal/memory/primary.go) keeps
pending withdrawals in the host checkout's Git metadata, outside the
searchable tree. Pending markers invalidate old results and mask superseded
passages from local recall. Reconciliation advances the local
generation so earlier results cannot return. Only the configured branch supplies
Primary context. Rio verifies local commits after startup recovery.
Under the [revision policy](../specs/rio-memory-sources.md#revision-lifetime),
Rio retains source revisions across turns and pins them for lookup and
delivery. Successful saves and syncs retire obsolete context for the next
turn. Withdrawals and lost grants stop affected delivery immediately.

The [turn adapter](../../kiki-rio/internal/voice/memory_turn.go) adds eligible
Memory proposals to a General or selected Activity definition. The
[realtime adapter](../../kiki-rio/internal/voice/realtime.go) gives each local
result a continuation sequence. Only Memory proposals remain during lookup.
Voice [decodes tool arguments](../../kiki-rio/internal/voice/memory_args.go)
into typed queries and edits. Voice rejects explicit nulls for optional
source and line selectors before Memory can apply defaults. Memory resolves
match numbers against the current lookup and only allows reads within the
original citation. Voice owns cancellation and delivery. Memory checks
the source, revision and current grant. The writer retains verified references and citation targets
only after Memory rechecks the reply for delivery.
For explicit General and shared DCS requests the [change resolver](../../kiki-rio/internal/memory/change.go)
binds an admitted utterance before inference and resolves a single edit.
Each scope retains its own verified Primary citation metadata so a
later request can identify a document, commit and passage. The publisher
checks current write authority independently of that lookup evidence.
The [Supporting Task worker](../../kiki-rio/internal/voice/memory_maintenance.go)
selects evidence, schedules inference and evaluates proposals outside the
voice loop. [Maintenance storage](../../kiki-rio/internal/memory/maintenance.go)
checks the pinned tip and stages approved edits through the same local
publisher as explicit changes. See the [Supporting Task rules](../specs/rio-memory-sources.md#supporting-tasks).
The [publisher](../../kiki-rio/internal/memory/publish.go) serializes
local commits and restart recovery with Primary withdrawal. Neither operation
contacts a remote. For a standalone request, [Memory](../../kiki-rio/internal/memory/sync.go)
checks each selected registration independently of Activity lookup.
Read-only sources can receive fast-forwards. Each source has its own Git
timeout. Voice resumes its response timer when the results arrive.
A save requires a writable Primary. Only the worker that created
the commit can initiate the requested follow-up sync. Recovery never repeats a transfer.
After local recovery and verification, Rio starts serving immediately.
The session starts one [background check](../specs/rio-memory-sources.md#process-startup)
with a shared five-second deadline. Memory compares advertised remote tips
with the initial pins without downloading history or updating local state.
A slow or different remote leaves conversations and pinned Training lessons
on their local revisions. Registry reload stays local. The management service retains a
[read-only startup report](../ipc/rio-local-lifecycle.md#memory-startup-results)
for desktop settings without sending audio or conversation events.
During operation Rio handles direct user
requests across Activities for either role. Rio enforces live transfer grants and leaves merges to
the operator. A change ends the tool sequence. An expired provider cannot
receive a continuation.
The relay's ordinary read rules and the client's own tools stay separate.

The voice owner dispatches [lookup](../../kiki-rio/internal/memory/lookup.go)
off the delivery loop. A late result must still belong to the active generation.
The [conversation log](../../kiki-rio/internal/voice/conversation_log.go)
retains published text for all paired devices in the conversation.
[Model history](../../kiki-rio/internal/voice/shared_conversation.go)
separately checks source validity and excludes Activity-only material.
Pending speech remains bound to its source and selected voice device.
Activity retirement stops affected delivery and cancels outstanding lookup.
Rio requires acknowledged cleanup of affected provider items before conversation
reuse, including queued announcements and voice handoff to a new listener.
Rio owns working context across mandatory provider retirement. The
[shared conversation owner](../../kiki-rio/internal/voice/shared_conversation.go)
orders eligible General exchanges by admitted turn, independently of
transcript arrival. For a public Activity check it may include the
capability ID and completion status. It excludes the tool payload and
Activity speech, which can describe live state.
The replacement receives a bounded, quoted transcript before accepting
input. Source-dependent answers keep their registration lifetime. A new
Conversation clears this context with the shared history.

From `kiki-rio/`, check the direct imports and full dependency tree against
the [package boundaries](#product-migration-and-verification). Exercise
temporary repositories separately from the provider and turn integrations.

```sh
go list -f '{{.Imports}}' ./internal/memory
go list -deps ./internal/memory
go test -count=1 ./internal/memory
go test -count=1 ./internal/voice -run '^Test(ExplicitMemory|Memory|Maintenance|SharedMemoryRequests|TrainingMemory|RecordAndSync|Feedback|Instructions)'
```

## Rio execution and module boundaries

### Current entry points

[CLI startup](../../kiki-rio/cmd/kiki-rio/main.go), supervised launch and
[managed startup](../../kiki-rio/internal/lifecycle/service.go) enter
[rioapp](../../kiki-rio/internal/rioapp/session.go). It selects one provider,
opens Memory for General realtime sessions and binds the registry before
starting [one loop](../../kiki-rio/internal/runloop/session.go). The loop
orders device events, deadline transitions and worker completions. A step
accepted during cancellation finishes before shutdown. The loop cancels
the session, stops the transport and waits for its workers before returning
managed close errors. Only then does composition release idle connections.

[Voice](../../kiki-rio/internal/voice/server.go) owns the listener, pending
launcher socket, device attachments, audio buffers and playback fences.
Losing a device retires its attachment. Existing author and writer departure
rules still apply to work bound to it. A replacement socket can join the
same service. Launcher retirement or listener failure ends the session.

At admission the loop binds a distinct
[request](../../kiki-rio/internal/runloop/request.go) to the operation,
conversation, Activity and input attachment. A response generation borrows
that identity. A queued receipt can outlive the generation, and a late
result settles only its original call. The
[delivery gate](../../kiki-rio/internal/runloop/delivery.go) orders cancellation
and each prepared model write. The [realtime adapter](../../kiki-rio/internal/voice/realtime.go)
consumes its permit at the socket. Device and Core relay writers check
the request when claiming a queued call. Core and devices retain execution
authority.

The loop serializes changes to the shared [conversation log](../../kiki-rio/internal/conversation/log.go)
and [Activity selection](../../kiki-rio/internal/conversation/selection.go).
The log owns the conversation ID, record order and retention limits.
Selection tracks the Activity, its Core binding and its revision. Changing
playback devices alone preserves both. [Voice](../../kiki-rio/internal/voice/shared_conversation.go)
checks which records each recipient can see and which the model can reuse
when it builds context.

| Entry | Processing order today |
| --- | --- |
| Voice Memory edit | [admitMemory](../../kiki-rio/internal/voice/memory_turn.go) binds the utterance and change job → the model proposes an edit → `startMemory` checks the call and target → the worker runs [`Job.Save`](../../kiki-rio/internal/memory/publish.go), stages the change and commits locally on success → `memoryCompletion` returns to `finishMemory` for settlement. |
| CLI source management | [run](../../kiki-rio/cmd/kiki-rio/main.go) selects `sources` before provider startup → [sources.Manage](../../kiki-rio/internal/sources/manage.go) reads and checks registrations → list returns them, registration mutations commit configuration, and [`memory.Storage`](../../kiki-rio/internal/memory/manage.go) checks roots and applies permitted document edits → the CLI returns output or an error. |
| Synthetic observation | [TestConditionalETAAlertUsesUpdatesAndRespectsCancellation](../../kiki-rio/internal/voice/conditional_alert_test.go) feeds a baseline to `Pilot.ObserveCondition` → the fixture's `handleConditionalAlert` registers a threshold → later samples drive the notice sink → cancellation suppresses further notices. The fixture uses Go `coremodule`. In production, [Rio](../../kiki-rio/internal/voice/conditional_alert.go) evaluates the verified World Model projection. |
| Independent inference | [Memory maintenance](../../kiki-rio/internal/voice/memory_maintenance.go) supplies a bounded turn → [text](../../kiki-rio/internal/text/turn.go) validates input and checks the binding before and after [provider exchange](../../kiki-rio/internal/voice/text_turn.go) → only the caller receives the reply. |

### Target packages and ownership

Rio owns the session. Voice attaches to it. The following names describe
Go packages under `kiki-rio/internal` and their internal inputs and outputs.
They specify the transition in [#1290](https://github.com/ryumiel/kiki/issues/1290)
without changing IPC.

| Package | Input → result | Exclusive responsibility |
| --- | --- | --- |
| `runloop` | `Request` (ID, origin, session and Activity binding), cancellation or completion → `Permit` or scoped `Outcome` | Serialize session events, start and retire requests, authorize each send and settle results against their original request. |
| `conversation` | `Transition` or recipient and scope → `ConversationView` | Own conversation IDs, ordered records, Activity selection and its generation. Project eligible records on each read. |
| `calls` | `Proposal` (request, model response and native call IDs, name, arguments) → `Call` → correlated `Result` | Allocate Rio call IDs and keep the sole bidirectional mapping, including call progress. Scope native IDs to their originating request and response. |
| `sources` | `RegistrationCommand` → `SourceRef` or error | Own registration identity, revision, permissions and revocation. CLI and startup use the same checks. |
| `memory` | `Lookup`, `Change` or `Sync` with source references and authority → versioned `Citation` values or `ChangeResult` | Own content versions, retrieval, local edits, recovery journal and Git synchronization. Keep local commit and explicit sync separately callable. |
| `world` | Scoped observation → immutable `Snapshot` | Maintain publication identity, units, validity, continuity and shared extrapolation within publisher authority. |
| `observer` | `Register`, `Cancel` or a snapshot → status and zero or more `Notice` values | Own Rio-local conditions, their baselines, alert lifetime and suppression. |
| `model/openai`, `model/grok` | Frozen `ModelRequest` → provider messages, response events and proposals | Encode approved context and tools, extract and serialize native IDs, track provider message order. |
| `voice`, `text` | Capture and playback events → input and acknowledgements, or `TextTurn` → private `TextReply` | Voice owns media buffers and interruption. Text validates the caller's bounded input and returns only its result. |

Both [managed startup](../../kiki-rio/internal/lifecycle/service.go) and
the CLI server paths use `internal/rioapp` to construct the session,
inject feature handlers and attach transports. The CLI source command
can construct just registration and storage. Composition connects the
concrete transport to the loop through its handler interface. The loop
stores no media, model or feature state. Adapters consume common request
and call values. Features never receive the service, import the loop or reach
through it to mutate a sibling. Memory imports sources. Observer consumes
world values. Neither imports media, text or model implementations.

For observations authorized for Rio, the common path feeds World Model
once per accepted update. The [DCS relay](../ipc/rio-voice-v3.md#dcs-core-relay)
preserves Core's data semantics. Rio owns DCS watches and speech selection.
Utterance context, permitted queries and conditions use projections of
the same snapshot and evidence. A synthetic producer can supply that
snapshot directly to Observer and collect notices without a session.
Only the permitted projection reaches a model. Target handlers keep
private field mappings and check authority at execution. In particular,
the DCS handler binds calls to the verified Integration route. Device and Memory
calls need only common call data and their own authority.

### Ordering and failure cases

The loop prepares immutable input and posts slow work back as tagged
completions. A call ID correlates results. It grants no permission.
For each external effect the loop binds a single-use permit to the
request, destination and prepared payload. The sender consumes it at
the start of that write, after queueing, configuration and history
cleanup. Consumption and revocation share one ordering point. Check
the live request, owner, connection, grant and cited versions there.
Use the same gate for each subsequent send. Storage and execution owners
still validate the target immediately before mutation.

| Event to inject | Observable result |
| --- | --- |
| Revoke a grant or withdraw a citation after preparation, then repeat while model configuration blocks | Release the writer. The affected payload is sent **zero times** in both cases. Reusing the permit also fails. |
| Cancel while guidance audio is playing | The loop retires pending execution. A later playback acknowledgement cannot start it. |
| Cancel after dispatch or switch conversations, then deliver a late result | Only the expected provider on the original authenticated connection with valid result authority can settle a still-pending call once. The loop attributes it solely to the original request, with no replay or new response. |
| Replace or revoke the original connection and re-register the owner with the same IDs | Retire pending result authority. Reject late results from both the retired connection and its replacement for the old call. Neither can settle it or trigger a retry. |
| Restore history, deliver a live record or reuse provider context after access narrows | Keep published text in order for authorized devices in the same conversation. Recheck current evidence and audience for unpublished results, pending audio and model reuse. Invalidate unsafe model context before reuse. |
| Hand playback to another device and interrupt it | Voice preserves the confirmed offset, retires old buffers and stops the affected output. The loop rejects stale acknowledgements. A media change alone preserves conversation and Activity. |

The [Activity authority decision](../adr/activity-capability-and-client-boundaries.md#provider-authority)
still binds hosted Core calls to the paired Integration and current
authenticated connection. Revocation invalidates the grant even on
re-enrollment with identical names. No local read exception is introduced
by this transition. [#1249](https://github.com/ryumiel/kiki/issues/1249)
owns that review.

For a mixed utterance, admit one request. Route the model's distinct
Memory and Activity intents separately and report each outcome once.
Memory receives the explicit operation, target, origin and Activity,
checks source permissions and never branches on Activity names. Under
[#1278](https://github.com/ryumiel/kiki/issues/1278), Primary is readable
across Activities and Secondary retains its registered scope. A failed
save cannot replay Activity input. Training owns grading and progression.
The Rio job retains the lesson across device changes without personal identity.

For [Activity instructions](https://github.com/ryumiel/kiki/issues/1252),
the operator designates eligible Secondary sources. The Activity selects
documents, roles and replacement points. Memory supplies version evidence
and excludes instruction documents from ordinary search, reads and citations.
Rio checks role and scope before building model input. General uses its
internal definition. Adapters never search repositories or grant access.

Independent text retains the [caller contract](#independent-text-turns).
Supply only caller-selected messages. No shared history, playback, event
publication or execution rights follow from inference. A validated proposal
returns to the caller for separate authorization.

### Product migration and verification

Move each decision once. A5 can run against the existing service loop,
and A6 can run against the existing codecs. A6 transfers the decision
handlers together, retaining one event loop. Preserve the checks at
`providerWriteBegin` and after blocking writes in
[realtime.go](../../kiki-rio/internal/voice/realtime.go). Compare traces
in tests only. Rio composition owns the Memory startup binding.

| Unit | Product connection and temporary code to remove | Regression proof |
| --- | --- | --- |
| [A1](https://github.com/ryumiel/kiki/issues/1295) | CLI and startup share registration policy and source references in `sources`. | Compare startup and CLI acceptance, permission changes, revoked references and allowed edits. |
| [A2](https://github.com/ryumiel/kiki/issues/1296) | Memory owns lookup, local publication, maintenance storage, recovery and sync. The CLI uses Memory directly for document edits. | Restart after withdrawal, read before retry, verify one local change and invoke sync independently. |
| [A3](https://github.com/ryumiel/kiki/issues/1292) | Route existing tool handlers through Calls. Keep DCS binding in its handler and remove provider-local maps and DCS wrappers from common calls. | Reuse a native ID across requests. Match both results and exercise real device and Memory handlers without DCS fields. |
| [A4](https://github.com/ryumiel/kiki/issues/1291) | Delegate shared records and Activity selection from attachment handlers, then remove their state copies. | Restart, reconnect, change audience and hand off playback. Inspect conversation and Activity without audio. |
| [A5](https://github.com/ryumiel/kiki/issues/1293) | Plug both codecs into the existing realtime writer with A3 correlation. Remove inline conversion when fixtures agree. | Replay equivalent and malformed responses. Compare tool sets, native IDs, instruction timing, result and audio order. |
| [A6](https://github.com/ryumiel/kiki/issues/1294) | Feed existing server events to the loop with A3 and A4. Use the current writer behind its permit interface. Remove legacy admission, cancellation and settlement decisions at cutover. | Run the ordering cases above against the existing transport with controlled waits and count sends and settlements. |
| [A7](https://github.com/ryumiel/kiki/issues/1297) | Switch managed and CLI startup to Rio composition. Attach media and isolated text, then remove Voice-owned session startup and forwarding shims. | Test both launch paths, interruption, Training handoff under the integrated policy and text with no media or implicit tools. |

As each feature lands, run its part of the following checks from
`kiki-rio` alongside the [Memory checks](#rio-memory-boundary). The Observer,
loop and composition commands apply when their packages land.

```sh
go list -deps ./internal/observer
go test ./internal/observer
go list -deps ./internal/runloop
go test ./internal/runloop ./internal/rioapp
go list -deps ./cmd/kiki-rio
```

For Memory and Observer, fail on a missing package or any transitive path to `internal/voice`,
`internal/voiceruntime`, `internal/text`, `internal/model` or its adapters,
`internal/runloop` or `internal/rioapp`. Exercise Memory directly with a
temporary source and Observer with valid, stale and cancelled samples.
Require the same results as the product handlers without a provider or
microphone. Check that the CLI reaches the new composition and that the
loop itself has no media or provider implementation dependency. Inspect
both startup paths and loop fields as well. Passing
imports cannot detect a second call map, journal, alert list, media
buffer or provider message state hidden behind an interface.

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

Protected peers negotiate device publication (`device-capabilities/2`),
Core relay (`scoped-relay/1`) and activity selection (`activity-selection/2`)
independently. The Core envelope name `core_relay_publish_v2` identifies
the message shape. A provider can implement a new tool and publish its complete catalog on the
existing connection. Rio accepts the tools and their context together. New
tool names and arguments within the negotiated schema require no Rio rebuild
or redeployment. Replacing one provider's catalog leaves the others available.
See [device publication](../ipc/rio-voice-v3.md#device-capabilities) and
[Core publication](../ipc/rio-voice-v3.md#dcs-core-relay) for negotiation and
execution rules.

[Radio Training](../specs/radio-training.md) runs independently of Core.
The [standalone and paired paths](../../kiki-rio/README.md#fallon-training)
use the same [Rio lesson](../../kiki-rio/internal/training/lesson.go).
The [exchange](../../kiki-rio/internal/voice/training_exchange.go) makes one
[Training decision](../../kiki-rio/internal/voice/training_activity.go)
using the approved lesson inputs. It proposes an action, line and optional
assessment. Rio assigns the speaker from the action and stage.
Only explicit user requests enter common Memory handling. Review explains the retained result without regrading.
The common speech adapter selects the local Kokoro voice for the action.
Rio maps the selected
`flight_training` Activity to the existing `training` source scope.
The [Memory worker](../../kiki-rio/internal/voice/memory_turn.go) verifies
citations for local Activity model requests using the same checks as the
realtime writer. The common voice path carries the result scope through
synthesis and delivery. A separate Memory announcement has
no playback credit. See the [ownership decision](../adr/standalone-training-state-ownership.md)
and [device tests](../../kiki-rio/internal/voice/training_exchange_test.go).
The common Activity
path owns model work, request cancellation, output scheduling, deadlines,
device selection and playback checks. The lesson accepts a final decision
for one response. Only a verified completion for that response can change
the scene. An interruption invalidates the response and preserves the
required instruction for the next turn.

| Event in Training | Result |
| --- | --- |
| Start and finalized answer | Pin one lesson per selection. Retain the original answer and stage per attempt. A fresh retry gets a new attempt. |
| Explicit feedback on the last attempt | Only this request may read the current lesson’s last result. One explanation from the same model has no tools or playback credit. Keep prior results out of later decisions. |
| Final decision and complete measured playback | Award credit once for the matching response. Completion leaves the lesson available for review. Private assessment updates only its own attempt. |
| A leaves while B has voice | Continue on B. Losing B retires its delivery and holds the lesson without a reconnect deadline. Selecting voice again allows an explicit repeat with a fresh reservation. |
| End or required Instruction revocation | End the affected lesson even offline. Reject outstanding work and release lesson state. |
| Conversation restart, job end or Rio restart | Discard the lesson. A new job starts empty. |
| Temporary model or speech failure, or playback timeout | Report the failure and keep the stage. Retry or repeat in the same Rio lesson. |

The [remote guide](../ipc/remote-client.md#verification-and-qualification)
records scoped Mac and iOS results. The iOS client uses native Swift media
and the Rust worker. Protected Go v3 and the retained plaintext v2 adapter
have different admission rules. Local socket permissions do not authenticate
a network peer. See the [remote deployment decision](../adr/remote-client-deployment.md)
and [remote spec](../specs/remote-client-voice-session.md#qualification-boundaries)
for access and physical qualification limits.

### World Model consumers

In the [World Model exchange](../ipc/rio-voice-v3.md#world-model-exchange),
the Activity defines meaning, units, scope, freshness criteria and limits.
Core qualifies sources and computes domain values. Integration carries the
allowed subset on its verified publication. Rio indexes that subset once
and stores aircraft, seat, estimated power, weight on wheels, channel rosters,
altitude, mission time, fuel, destinations and warnings.
Registration alone exposes no field name, description or value to the model.

- Shared DCS turn context uses aircraft, seat, power and weight on wheels.
  At input completion copy only the latest valid candidates for the input
  channel. An explicit addressee belongs to that turn. Never reconstruct
  earlier lists, fetch on receipt or infer recipients from frequency.
- [Mission time](../ipc/rio-voice-v3.md#mapped-query-completion) is the
  first local read. Choose one route per request. Delegate to Core when the
  authorized local evidence cannot meet the accuracy requirement. Keep
  pending results bound to their original scope and dependencies.
- For [condition alerts](../specs/interaction-model.md#condition-alerts),
  Core supplies ordered, qualified fuel, destination ETA and warning
  observations with units and source identity. Core computes ETA.
  Integration verifies origin and coverage on the existing connection
  and forwards changes. Rio owns registration, replacement, cancellation,
  comparison, first matches, wording and speech timing. A data gap suspends evaluation in Rio.
  There is no legacy fallback or new direct Core connection.
- [Mission timers](../specs/interaction-model.md#mission-timers) follow
  a verified run across seat and Activity changes. A gap suspends the next
  check and pending speech. Only the same owner and voice operation can
  resume them from a fresh observation.

Only a registered watch can turn an observation into a condition alert.
The [observation examples](../specs/world-model-observations.md) leave
flight phase and altitude conditions outside this change.

## Strict Boundaries
To maintain system modularity and prevent tight coupling with simulation-specific protocols, the following boundary rules are enforced:

### 1. No Simulation Dependencies
Rio **MUST NOT** have any direct dependency on:
- **DCS-BIOS**: Low-level cockpit telemetry protocol.
- **VAICOM PRO**: Comm automation and patching logic.
- **DCS Lua**: Game-side script integration.
- **DCS patcher internals**: install mutation, elevation flow, backup recovery, or patch-state management from `crates/kiki-tools`.

*Reasoning: Core owns simulator validation and execution. Integration interprets the verified binding. Rio should remain simulation-agnostic where possible.*

### 2. Contract-Only Communication
Integration holds the verified Core connection. Rio uses the
[scoped relay](../ipc/rio-voice-v3.md#dcs-core-relay). The direct
`--connect-core` route is retired. Pairing alone grants no Core authority.

The following interfaces belong to Core and its direct clients:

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

A direct SSE consumer must reload `GET /v1/state` after `resync_required`.
Rio relies on the verified publisher for fresh observations.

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
