# Rio Architecture

The accepted boundary and simulation decisions are recorded in
[ADR-021](../docs/adr/conversation-provider-and-core-simulation.md).

## Ownership and flow

Rio owns conversation policy, context selection, provider-call correlation and tool mapping.
Core owns authoritative state, units, recipient resolution, eligibility and execution.
Frontends request operations and display results; they do not acquire simulation authority.

`index.ts` composes `ConversationSession`, a selected `ConversationProvider`,
`RioCoordinator` and `CoreStateClient`. Provider authentication and wire encoding stay in
adapters. `GrokProvider` wraps the existing xAI WebSocket implementation; the explicitly
selected `DeterministicProvider` is an offline test double. No routing or automatic provider
failover exists. Selection changes require session replacement or process restart.

Source layout under `rio/src/`: `conversation/` (session, providers, tool mapping), `coordinator/`
(`RioCoordinator` as the Core WS client, plus the intent recognition, templates, slots, and grading
modules kept for the simulation harness), `core/` (`CoreStateClient`, the HTTP/SSE unified-state
subscription), `data/` (checklist and intent-definition loaders), `realtime/` (the xAI realtime
WebSocket client), `transport/` (the audio server, binary audio codec, and bind/token helpers),
`validation/` (tool request and response schema validation), and `contracts/`
(generated types and constants).

The shared tool path is:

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

## Provider and media boundary

[The internal provider interface](src/conversation/provider.ts) covers configuration,
capabilities, health, context, turns, interruption, transcripts and complete tool proposals.
The proposal promise delivers the correlated result; `null` suppresses obsolete or duplicate
work. The adapter alone translates turn submission, interruption and result continuation into
provider response-create/cancel operations.

PCM transport is optional in the implemented provider interface. Grok consumes and produces
24 kHz PCM through `provider.pcm`. The deterministic native-media adapter exercises
configuration, context, readiness/failure, transcripts, tools, interruption, replacement
and cleanup without real audio. It is neither an Airbridge client implementation nor
an OpenAI provider adapter. Kiki implements no personal credential reader/refresh owner
or native WebRTC stack. Provider credentials must not enter Core control messages.

The accepted transition is specified below; the current optional PCM/native capability
is an internal seam, not a frozen native-client contract.

The intended initial native profile is `gpt-realtime-2.1`, `marin`, English aviation PTT,
represented in `conversation/policy.ts`. It does not alter Core schemas. The reported Airbridge
experiment established compatibility for its tested account/model/conditions; production audio,
tool round trips, credential renewal, reconnect reliability and entitlement remain separate
qualification work. OAuth feasibility is not a prerequisite for this offline preparation.

## Lifecycle and recovery

This section describes the implemented baseline. Native-client operation closure and
playback requirements in the transition section remain new work.

| Lifecycle | Authority and terminal behavior |
|-----------|----------------------------------|
| Logical conversation | `ConversationSession`; replacement detaches the old provider and settles pending delivery without replay |
| Provider connection | Adapter; Grok retains its backoff/fatal-error policy, native test double uses explicit recovery |
| PTT utterance | `ConversationSession`; first press wins, release submits one nonempty PCM turn (or native PTT turn), 20 s deadline aborts unsubmitted input and notifies the composition to release fallback ownership and publish idle |
| Response | Adapter; interruption suppresses subsequent output and disables continuation for already pending tool results; wire cancellation is capability-specific |
| Tool invocation | Shared session; one dispatch per provider call ID, with a separate Core trace ID |
| Execution outcome | Core; speech interruption does not cancel or undo a dispatched action |
| State cache | `CoreStateClient`; every stream connection and resync request fetches a new authoritative snapshot |

A replacement session ignores callbacks retained by the previous provider. Adapters must also
reject events from previous transport generations; Grok checks socket generations and retired
response IDs. Grok serializes continuation until the proposing response and all outstanding tool results
finish. PTT interruption waits for response termination before another response-create; a
missing `response.done` at the 30 s response deadline recycles the provider connection and
discards the pending utterance. Grok advertises local suppression, sends no `response.cancel`,
and queues the next turn until `response.done`. Interruption suppresses subsequent old-response events; it does not truncate PCM
already queued in Core playback. Native playback interruption belongs to the native adapter.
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
settles pending deliveries even when no UI consumes events.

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

This section describes required new work under
[ADR-021](../docs/adr/conversation-provider-and-core-simulation.md), not implemented
capabilities. Cross-module topology belongs to
[Rio boundary](../docs/arch/rio-boundary.md), and observable lifecycle requirements
belong to the [native-client spec](../docs/specs/native-client-voice-session.md).

### Provider adapter and native worker

Rio's adapter owns provider configuration acknowledgement, input commit, response
creation/cancellation and provider-item reconciliation. It reuses the shared validated
tool path. Provider WebSocket and Rio-owned native WebRTC are both candidates; the
client hop does not select the provider hop. The initial local media design should
reuse 24 kHz mono PCM16 where practical, without extending legacy six-byte frames
silently. Exact formats and framing remain future contract work.

If a supervised native worker is selected, it owns peer mechanics, codecs and bounded
media transfer under Rio's configuration and generation. It captures no microphone,
opens no default speaker and makes no tool or conversation-policy decisions. Do not
launch the Airbridge application as the worker. A binding or worker must demonstrate
external PCM injection/extraction, complete tool/result events, interruption, teardown
and target-platform packaging before selection. Native transport does not prove
endpoint echo cancellation; that belongs to the client device pipeline.

Worker IPC must be private, versioned, bounded and fenced by parent/session generation.
Parent death terminates the worker. Worker loss makes Rio close admission, retire the
response, invalidate output, request client playback abort and settle pending delivery.
Unresolved dispatched actions remain unknown; restart creates a new generation without
replay. No worker implementation or IPC schema currently exists.

### Missing lifecycle and client seams

The current proposal carries a call ID but no response/operation identity. The new
adapter/session boundary must supply both and check admission immediately before Core
dispatch, including queued proposals after interruption or End. Provider connection
generation alone cannot enforce closure of a client voice operation.

The current `native` capability permits release without appended PCM. A provider worker
receiving client audio needs explicit input-presence and final-input accounting;
selecting that capability alone cannot prove a complete utterance. Identified output,
playback progress and provider item/content mapping also need new seams. A native peer's
internal playout is not evidence of what the downstream client rendered.

Current composition routes status, transcript and PCM output to Core. Native clients
need explicit authenticated admission, version/capability readiness and a designated
input/output owner. Media must be paired to its control attachment with an expiring,
one-use authorization; control loss revokes media admission. Authenticate the client
and intended endpoint, reject unauthorized browser Origins, and do not reuse the Core
IPC token for client pairing. The initial client is a SystemAgent endpoint; it cannot
claim TX1/TX2 authority, a trusted radio recipient, or prior local-recognition rejection.

One cloud input source is selected explicitly; Windows fallback and the native client
cannot silently compete. Source changes end the prior media operation and acquire a
fresh lease. The Windows local fast lane retains its own eligible actions. Windows
headset output requires a separate client integration, not automatic duplication through
Core's current audio sink.

A bounded in-memory outcome ledger is new Rio work, separate from provider delivery
promises. It correlates observed Core results to their originating operation and trace;
it cannot restore responses already discarded by the coordinator's correlation timeout.
Retention and expiry must be explicit. This adds neither durable recovery nor
cross-restart idempotency.

### Credential and protocol ownership

One credential owner inside the Rio service boundary handles the selected personal
route and its renewal. Direct access feasibility is accepted; implementation still
qualifies lifecycle/errors for the selected route. A worker receives only needed material
via private IPC. Native UI may assist explicit setup but is not a runtime token broker
or refresh owner. Do not copy Airbridge's private credential store or create competing
refresh owners. Long-lived secrets stay out of URLs, transcripts and diagnostics.

Client wire formats, worker protocol, exact queue/deadline/retention budgets, credential
storage and packaging remain unresolved. Before shipment, register approved client
contracts in [the registry](../contracts/README.md), add their companion IPC narrative,
and establish measured finite bounds and failure tests. These docs define behavior and
ownership only; current Core schemas and legacy audio framing remain authoritative.

## Coverage and qualification

The supported tool subset and commands live in [README.md](README.md).
The [simulation control-loop harness](tests/sim/control-loop.ts) starts separate macOS Core
and Rio processes, authenticates with fixture tokens, and injects delayed results and
connection loss. It also verifies raw duplicate traces, incompatible versions, stale state,
Core rejection and resynchronization. The simulated runtime admits one control peer and
starts no Rio supervisor, so this deployment has one explicit conversation owner.

These checks establish offline macOS process/protocol behavior only. They do not establish
Windows/DCS execution, LAN/firewall behavior, real-network security performance, live Grok,
live OpenAI, production Airbridge, microphone/playback or VR qualification.
