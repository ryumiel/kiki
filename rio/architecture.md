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

PCM transport is optional. Grok consumes and produces 24 kHz PCM through `provider.pcm`.
A native endpoint can keep capture, playback and WebRTC entirely outside Rio; it has no PCM
interface requirement. Provider and Core control messages never contain OpenAI credentials.

The native-media deterministic adapter tests the intended Kiki-facing Airbridge boundary,
including configuration, context, readiness/failure, transcripts, tool results, interruption,
replacement and terminal cleanup. It is **not an Airbridge implementation**. Actual Airbridge
integration requires a separately agreed tool-capable transport; the current Airbridge
transport rejects tool/function events. Kiki implements no Codex credential reader, OAuth
refresh owner, Swift bridge or native WebRTC stack.

The intended initial native profile is `gpt-realtime-2.1`, `marin`, English aviation PTT,
represented in `conversation/policy.ts`. It does not alter Core schemas. The reported Airbridge
experiment established compatibility for its tested account/model/conditions; production audio,
tool round trips, credential renewal, reconnect reliability and entitlement remain separate
qualification work. OAuth feasibility is not a prerequisite for this offline preparation.

## Lifecycle and recovery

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
