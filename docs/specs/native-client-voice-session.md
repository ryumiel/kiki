# Native-Client Voice Session

**Status:** Accepted intended behavior; native-client service and direct OpenAI
integration are not implemented.

## Purpose and scope

A pilot needs a native Kiki client that can start, speak, interrupt and end a
conversation while reporting cockpit actions truthfully. This specification owns
that observable behavior for Airbridge Kiki mode and future native clients.
[ADR-021](../adr/conversation-provider-and-core-simulation.md) owns the decision;
[Rio boundary](../arch/rio-boundary.md) owns topology and trust boundaries;
[Rio architecture](../../rio/architecture.md) owns internal seams and current limits.

The initial scope is one controlling client, one active input owner and one
playback sink. The first journey uses simulated Core on the same Mac. Multi-speaker
sessions, multiple sinks/observers, full voice-history restoration, automatic provider
failover, generic extensions and expanded COMMS/Jester coverage are non-goals.
Existing Windows/local/Grok behavior remains governed by its current owners.

An **attachment** is an authenticated client connection. A **voice operation** begins
with explicit Start and ends with End or loss/expiry. An **utterance** is one admitted
PTT capture. A **response** is provider work whose tools/output can be retired
independently of actions already dispatched to Core. A fresh operation uses a new
session generation; reconnect does not restore the old operation's authority.
These are semantic identities, not wire field definitions.

## Requirements

### NC-01 — Start, readiness and capture

The client shows its configured endpoint, pairing state, readiness and useful recovery
when Rio is unavailable. Operator-launched Rio is sufficient for the first journey;
automatic service installation/start is not required. Repeated Start while an operation
is active must not create a competing provider session.

Attachment and readiness alone never activate capture. Start explicitly opens a voice
operation; PTT admission governs input. Capture requires OS permission and explicit
voice/PTT activation. A new permission prompt on every press is unnecessary. Bounded
local pre-roll may exist only within that explicit activation policy and is transmitted
only for an admitted utterance; denied or expired admission discards it.

Rio grants input only after provider configuration acknowledgement and client media
readiness. A rejected PTT press receives an explicit result. Core synchronization and
authenticated control readiness gate tool execution independently: voice readiness
cannot imply cockpit action readiness. Client, Rio, provider and Core health must be
distinguishable. Airbridge Kiki mode opens no provider session and receives no provider
credentials.

### NC-02 — Client ownership and authorization

Version and required capabilities are agreed before Ready; unsupported mandatory
features fail explicitly. Only the authenticated, current attachment may acquire input
and designated output ownership. A second controller or competing cloud input source
receives a clear busy result. A stale attachment or forged/expired media authorization
cannot retain authority. Control loss invalidates associated media admission.

Switching the cloud input or output owner ends the old media operation and requires a
fresh lease. Windows local fast-lane actions remain available independently. The native
client requests SystemAgent conversation; it cannot submit arbitrary Core tools,
provider instructions, credentials or function results, fabricate cockpit state, or
assert trusted radio-routing context.

### NC-03 — PTT commit and input failure

An accepted press admits one utterance. Pressing during output immediately stops local
playout and initiates NC-04 before successor output is admitted. Repeated press/release
commands cannot create duplicate turns. Release identifies the final input position;
Rio commits once only after the complete preceding audio is present. Provider VAD or
automatic response policy must not race the explicit commit.

Reordered media is accepted only within declared finite buffering bounds. Missing
input, including a missing final segment, reaches a bounded deadline and aborts the
utterance explicitly; partial speech is not silently committed. Empty release stays
idle. Held PTT has a finite deadline; expiry, explicit input abort, device change or
input overflow discards uncommitted input and reports a reason. Recovery requires fresh
admission and never automatically replays buffered speech.

### NC-04 — Playback and interruption

Generated, delivered, queued and played audio are distinct. The active client reports
the highest contiguous rendered sample on the identified output timeline, excluding
discarded frames and conservatively accounting for device buffering. Enqueueing or
consuming an engine buffer is not proof of audible delivery. The implementation defines
the measurement point and sample-rate conversion so positions are comparable.

Interrupt stops local playout first and records that conservative position. Rio retires
old output, cancels provider generation and reconciles provider history to what the
client actually played. Output identity maps to provider item/content identity inside
the adapter. If reliable reconciliation is unavailable, replace the provider session
before a successor turn. A Rio WebRTC peer's playout cannot substitute for downstream
client playback accounting.

Both Rio and client discard late audio/completion events for retired output. Provider
response completion, cancellation acknowledgement and client playback completion are
separate facts. Old completion cannot release a new input lease. Output gaps, blocked
playback, output overflow and device changes stop/reconcile the affected response;
they never claim complete delivery. Device changes require renewed media readiness.

### NC-05 — End and bounded loss detection

End stops capture and playback locally before waiting for a terminal acknowledgement.
At Rio's operation-closure point, End, observed control loss or attachment expiry revokes
admission, retires the response, aborts uncommitted input and invalidates output. Rio
closes the provider session within a declared bound independent of UI consumption or
later outcome observation. Core and unrelated services remain running.

No proposal still undispatched at closure may subsequently reach Core, including one
queued before closure. Check current operation and response authority immediately
before dispatch; a live provider connection alone is insufficient. A fresh attachment
cannot inherit an old response's dispatch authority. Interruption likewise rejects
undispatched tools from its retired response.

Observed control loss stops local media. Silent half-open loss is detected by a bounded
heartbeat/lease timeout at both client and Rio; instantaneous remote-loss detection is
not promised. The declared detection and subsequent cleanup bounds are independently
testable. Provider replacement or native-worker loss closes affected admission, retires
output and settles delivery without replay; a worker must also terminate on parent exit.

### NC-06 — Actions and observed outcomes

Only a complete, validated, currently admitted proposal can enter the shared Core path.
Duplicate proposals cannot dispatch twice within the declared operation scope. Speech
interruption and End do not undo an already-dispatched action. An observed Core execution
result remains truthful even when speech was interrupted; it cannot restart old speech.
A sent request, spoken acknowledgement or provider completion is never proof of execution.
Timeout, lost connection or lost correlation remains unknown. Simulation execution means
recorded simulated execution, not a DCS effect.

Rio must add a bounded in-memory outcome ledger separate from provider-delivery promises,
correlated by Core trace and originating operation. It retains only results actually
observed within the coordinator's correlation window. It does not recover late responses
already discarded by that coordinator. After End, a client may inspect retained outcomes
without restoring the old operation. Expired/not-retained results must be distinguishable
from observed rejection, observed execution and unknown outcome.

The implementation declares retention duration and capacity. This ledger is new work;
current session cancellation provides no such independent retention. It promises neither
persistent recovery nor cross-restart idempotency. Unknown actions are never replayed
automatically.

### NC-07 — Reconnect and finite resources

Reconnect fetches fresh state and requires an explicit new voice operation. Fresh Start
after End works without process surgery and creates a new generation. It restores no
old audio, tool authority or uncertain action. Core reconnect/resync must establish the
authoritative state baseline before admitting tools.

Every media queue and pending control path has finite capacity/deadlines. Control has
reserved capacity independent of media; a slow consumer cannot block closure. Overflow
aborts the affected turn with a visible reason rather than growing latency indefinitely
or silently dropping control. Queue sizes, held-PTT/final-frame deadlines, loss detection,
provider close and ledger retention bounds must be selected and tested before shipment.
This specification sets no unmeasured latency guarantee.

## Contract authority and unresolved design

[contracts/README.md](../../contracts/README.md) remains the authority registry.
[Core-Rio IPC](../ipc/core-rio.md) and the registered request/response/state contracts
continue to govern cockpit interaction. The
[legacy desktop audio protocol](../ipc/desktop-rio-audio.md) is not the new client
protocol and must not be silently extended.

Exact client wire schemas, companion IPC definitions and private worker protocol remain
deferred. Design must distinguish operation generation, attachment, input lease,
utterance, output, audio sequence and command-request identity without treating provider
call IDs as universal execution idempotency keys. Provider transport/library, credential
storage/renewal, packaging and numerical bounds also remain open. Resolve them in their
owning contracts/module docs before claiming implementation readiness. Direct intended
personal authentication feasibility is accepted and is not an additional research gate.

## Acceptance scenarios and verification

All rows are required implementation acceptance evidence, not claims that current tests
cover the new service. Use deterministic client/provider fixtures, simulated Core and
fault injection first; real devices/provider qualification is a separate authorized run.

| Scenario | Required observable result | Requirements |
| --- | --- | --- |
| Launch, pair, Ready, Start, End, fresh Start | Useful unavailable-service recovery; Ready captures nothing; no duplicate session; fresh generation without process surgery | NC-01, NC-05, NC-07 |
| Second client, stale attachment, forged media authorization, incompatible version | Explicit rejection; no unauthorized input, output ownership or tool dispatch | NC-02 |
| Duplicate release, reordered media, missing final frame, empty input, held PTT | At most one complete commit; bounded abort/idle; no partial or replayed turn | NC-03 |
| Interrupt during audio, queued proposal and provider completion | Last audible output stops; old events cannot resume it or admit a tool; new lease remains intact | NC-04, NC-05 |
| End/lease expiry immediately before dispatch | Zero dispatches from closed operation, even for already queued proposals | NC-05 |
| End/interrupt immediately after dispatch | Observed result retained truthfully, no undo and no resumed speech | NC-06 |
| Action timeout, correlation expiry, ledger expiry, process restart | Unknown or expired/not-retained is explicit; no invented success or automatic replay | NC-06, NC-07 |
| Half-open control, provider replacement, worker crash/parent exit | Detection and cleanup satisfy declared bounds; stale media/tools rejected; resources released | NC-05, NC-07 |
| Device route change, playback blockage, queue overflow, slow consumer | Bounded resources, stopped/reconciled output, useful reason, cleanup not blocked | NC-03, NC-04, NC-07 |
| Core reconnect, stale snapshot, client-supplied cockpit claim | Tools blocked until synchronized; Core remains authoritative | NC-02, NC-07 |
| Native OpenAI path or native client unavailable on Windows | Independent local speech still works; an explicitly configured, healthy Rio/Grok deployment remains usable without automatic provider failover | NC-02 |
| Rio process or selected provider unavailable on Windows | Independent local speech still works; cloud conversation reports unavailable, with no automatic provider failover | NC-01, NC-02 |

Instrument Core dispatch separately from provider result delivery to prove the closure
race and independent ledger. Measure interruption from user press to last audible sample,
including device buffering; report software stop separately. Record sample count and
latency distributions, target platform, devices, provider profile/transport, credential
route, dependency and source revisions. Qualify headset and speaker/echo handling
separately; provider-side WebRTC alone proves neither. No new Windows OpenAI availability
or default switch is established by passing the Mac client journey.

## Evidence pointers and agent context

| Evidence system and stable reference | Checked concern and result | Follow-up owner |
| --- | --- | --- |
| Git source: [provider interface](../../rio/src/conversation/provider.ts) | Inspected: internal capabilities/proposals exist; operation/response and played-output identities are absent | [Rio architecture](../../rio/architecture.md) |
| Git source: [session](../../rio/src/conversation/session.ts), [session tests](../../rio/src/conversation/session.test.ts) | Inspected: replacement fencing, bounded duplicate suppression and delivery exist; client admission and independent ledger are not implemented | Rio session implementation |
| Git source: [composition](../../rio/src/index.ts), [audio ingress](../../rio/src/transport/audio-ws.ts) | Inspected: current output goes to Core and legacy input is not the native-client service | Rio composition and future client contract |
| Git tests: [control-loop simulation](../../rio/tests/sim/control-loop.ts) | Existing Core validation/fault fixture; not run as native-client qualification and does not prove NC-01–NC-07 | Rio/client integration verification |
| Repository decision: [ADR-021](../adr/conversation-provider-and-core-simulation.md) | Accepted ownership direction; transport/library and deployment qualification remain open | Rio adapter and runtime composition |

Preserve Core authority, existing Windows/local/Grok behavior and no replay in subsequent
work. Do not infer the new semantics from the current `native` capability or session
cancellation. Use the behavior requirements with their owning contracts; do not derive
wire schemas from prose examples. Before creating implementation issues, check the
proposed scope against these acceptance criteria and resolve the design questions needed
for that scope. Follow [the repository issue workflow](../../WORKFLOW.md#creating-an-issue)
to record evidence, acceptance criteria and any remaining blockers.
