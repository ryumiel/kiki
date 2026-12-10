# Native-Client Voice Session

**Status:** Accepted intended behavior; Rio gateway/session and desktop transport
have offline actual-peer qualification. The direct OpenAI adapter has local fake
qualification. After two tool-stage failures, the third authorized live probe
passed the bounded adapter criteria. Four physical client journeys include two
failures, a reply with jitter/crackling and a fourth operator-reported smooth reply.
The shipped same-Mac software and scoped physical baseline use simulated Core;
broader qualification remains limited to the observations recorded below.

## Purpose and scope

A pilot needs a native Kiki client that can start, speak, interrupt and end a
conversation while reporting cockpit actions truthfully. This specification owns
that observable behavior for Kiki Frontend's native v2 conversation and compatible
v2 clients. Kiki's existing Rust/Tauri desktop is the first implementation target;
Airbridge is not a delivery or acceptance dependency.
[ADR-021](../adr/conversation-provider-and-core-simulation.md) owns the decision;
[Rio boundary](../arch/rio-boundary.md) owns topology and trust boundaries;
[Rio boundary](../arch/rio-boundary.md) owns internal seams and current limits.

For macOS Frontend v3, see the [Rio voice v3 lifecycle](../ipc/rio-voice-v3.md#provider-and-client-migration-requirements)
for End, detachment and reconnect behavior by mode.

The initial scope is one same-user client on the same Mac as Rio, one active
input owner and one playback sink. The [local client protocol](../ipc/native-client.md)
selects one private ordered connection and fixed audio format. The first journey uses simulated Core on the same Mac. Multi-speaker
sessions, multiple sinks/observers, full voice-history restoration, automatic provider
failover, generic extensions and expanded COMMS/Jester coverage are non-goals.
Existing Windows/local/Grok behavior remains governed by its current owners.

[General voice chat](general-voice-chat.md) owns the separately qualified
DCS-free conversation configuration. It reuses the shared native lifecycle
while replacing Core-dependent readiness and excluding domain action tools. The
qualification recorded here does not qualify that configuration.

An **attachment** is an authenticated client connection. A **voice operation** begins
with explicit Start and ends with End or loss/expiry. An **utterance** is one admitted
PTT capture. A **response** is provider work whose tools/output can be retired
independently of actions already dispatched to Core. A fresh operation uses a new
session generation; reconnect does not restore the old operation's authority.
These are semantic identities, not wire field definitions.

## Requirements

### NC-01 — Start, readiness and capture

The client shows its configured endpoint, connection authorization state, readiness and useful recovery
when Rio is unavailable. Operator-launched Rio is sufficient for the first journey;
automatic service installation/start is not required. Repeated Start while an operation
is active must not create a competing provider session.

The connection field identifies the host running Rio. Device choices belong to the client.
When a choice is unavailable, the client explains the known prerequisite or system route owner.
General identifies its independence from DCS and Core. The idle Training controls show
the existing spoken opener after Start. Active Training explains that End discards the drill.

The conversation footer gives the next action supported by the visible controls
and current observation. It offers Start when idle and ready, explains service,
authorization, device, observation and restart blockers, and gives hold and
release guidance during PTT. When an active operation lacks only provider
readiness, the footer shows “Session active. Voice provider unavailable.” End
remains available whenever eligible. The guidance stays visible through Start,
press, transmission, release and End at a 390 × 844 viewport.

Attachment and readiness alone never activate capture. Start explicitly opens a voice
operation; PTT admission governs input. Capture requires OS permission and explicit
voice/PTT activation. A new permission prompt on every press is unnecessary. Bounded
local pre-roll may exist only within that explicit activation policy and is transmitted
only for an admitted utterance; denied or expired admission discards it.

Rio grants input only after provider configuration acknowledgement and client media
readiness. A rejected PTT press receives an explicit result. Core synchronization and
authenticated control readiness gate tool execution independently: voice readiness
cannot imply cockpit action readiness. Client, Rio, provider and Core health must be
distinguishable. Frontend opens no provider session and receives no
provider credentials.

### NC-02 — Client ownership and authorization

The exact protocol version is checked before Ready. The authenticated local
connection owns input and output; a second connection receives busy. Connection
loss revokes all media authority. No separate lease service, media ticket,
capability registry or observer role is required in the native boundary.

Rio process configuration selects Kiki Integration or Kiki Frontend voice.
The [deployment matrix](../arch/rio-boundary.md#deployment-and-resource-matrix)
owns supported combinations. Kiki Frontend voice allocates no Integration PCM
ingress/output or Core audio socket. Invalid combinations fail before resource or
credential side effects. Changing the voice route requires restart and ends the old operation. There is no seamless
handover. Windows local fast-lane actions remain available independently. The native
client requests SystemAgent conversation; it cannot submit arbitrary Core tools,
provider instructions, credentials or function results, fabricate cockpit state, or
assert trusted radio-routing context.

### NC-03 — PTT commit and input failure

An accepted press admits one utterance. Pressing during output immediately stops local
playout and initiates NC-04 before successor output is admitted. Repeated press/release
commands cannot create duplicate turns. Release identifies the final input position and follows the audio on the same
connection; Rio commits once only when that count equals complete received input. Provider VAD or
automatic response policy must not race the explicit commit.
Rio installs the latest cached cockpit context before that commit and grants one
initial response only to a nonempty accepted turn. An unsolicited response, held
input, unconfirmed discard, or lost readiness carries no response or tool authority.
An actual tool result may earn one continuation while the same committed turn remains
current; each admission consumes its entitlement.

The ordered native transport accepts only contiguous audio; gaps or duplicates abort. Missing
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
The provider identifies response-generation completion independently of audio final
count and client playback. A text-only or tool-only response can finish without an
output identity. An already admitted tool result may still be delivered after
generation completes; interruption, renewed input, End, and readiness loss suppress
that delivery and any continuation. Rio emits identified output completion only after
real frames and an exact final count. Its five-second playback deadline applies while
received samples remain unplayed; the 30-second generation deadline covers missing
provider completion or required audio final count.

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
testable. Provider replacement closes affected admission, retires output and settles delivery
without replay. A future worker must satisfy equivalent cleanup, but is not part of v1.

### NC-06 — Actions and observed outcomes

In DCS mode the conversation surface reports Core action availability alongside the
observed voice state. A ready voice session remains usable when Core actions are unavailable.

Only a complete, validated, currently admitted proposal can enter the shared Core path.
Duplicate proposals cannot dispatch twice within the declared operation scope. Speech
interruption and End do not undo an already-dispatched action. An observed Core execution
result remains truthful even when speech was interrupted; it cannot restart old speech.
A sent request, spoken acknowledgement or provider completion is never proof of execution.
Timeout, lost connection or lost correlation remains unknown. Simulation execution means
recorded simulated execution, not a DCS effect.
The desktop presents a Core result alongside recognition only when session, trace and intent
identity agree. An interrupted or replaced session cannot transfer its result to a later
utterance; retained uncorrelated Core evidence remains independently visible.

Rio must retain a bounded in-memory outcome ledger separate from provider-delivery promises,
correlated by Core trace and originating operation. It retains only results actually
observed within the coordinator's correlation window. It does not recover late responses
already discarded by that coordinator. After End, a client may inspect retained outcomes
without restoring the old operation. Expired/not-retained results must be distinguishable
from observed rejection, observed execution and unknown outcome.

The Rio session now retains observed outcomes independently of provider-delivery
cancellation; its finite capacity and retention are recorded in
[Local client IPC](../ipc/native-client.md). It promises neither persistent recovery
nor cross-restart idempotency. Unknown actions are never replayed automatically.
Settled retention must not alone keep the Rio process alive after End.

### NC-07 — Reconnect and finite resources

Reconnect fetches fresh state and requires an explicit new voice operation. Fresh Start
after End works without process surgery and creates a new generation. It restores no
old audio, tool authority or uncertain action. Core reconnect/resync must establish the
authoritative state baseline before admitting tools.

When provider readiness returns during the same active operation, the client
enables PTT as soon as the current observation permits it. The pilot starts the
operation once and initiates each press explicitly. Provider readiness recovery
does not reconnect Rio, submit another Start, or initiate a press.

Every media queue and pending control path has finite capacity/deadlines. Control has
reserved capacity independent of media; a slow consumer cannot block closure. Overflow
aborts the affected turn with a visible reason rather than growing latency indefinitely
or silently dropping control. Queue sizes, held-PTT/final-frame deadlines, loss detection,
provider close and ledger retention bounds must be selected and tested before shipment.
This specification sets no unmeasured latency guarantee.

### NC-08 — Frontend and service ownership

The desktop Frontend attaches to a configured Rio service without requiring local
Core or runtime startup, its ports, a DCS installation or a local Rio supervisor.
It remains usable as a client when Core runs on another host. If Rio is unavailable,
display connection recovery guidance and keep the Frontend role.

The client window and session controls must be reachable on the declared platform.
Desktop client controls display Rio session, provider, client-device and Core-action
readiness without depending on a local Core bootstrap or its settings and state
stores. Runtime controls belong to the separately launched Integration product.

In native v2, End or quitting Frontend closes the client operation, capture and
playback. Rio and Core retain their own lifetimes. Any service management uses
explicitly selected process ownership. See the [application roles spec](application-roles-and-lifecycle.md)
and [desktop launch guide](../../desktop/README.md#rio-client-mode).

## Contract authority and implementation boundaries

[contracts/README.md](../../contracts/README.md) remains the authority registry.
[Core-Rio IPC](../ipc/core-rio.md) and the registered request/response/state contracts
continue to govern cockpit interaction. The
[legacy desktop audio protocol](../ipc/desktop-rio-audio.md) is not the new client
protocol and must not be silently extended.

The [v2 message schema](../../contracts/native-client.schema.json) and
[profile](../../contracts/native-client-v2.json) now define the local boundary.
[Local client IPC](../ipc/native-client.md) describes shared behavior and wire
limits. Actual gateway, session, adapter and media implementations own stateful
validation, finite runtime budgets and their tests.
Local adapter fixtures do not claim live provider qualification.

WebSocket is the first provider transport. Native WebRTC remains a future option
only when a concrete compatibility or media need justifies it; no worker protocol
or dual-transport implementation is required now. Direct intended personal
authentication feasibility is accepted. Local fake fixtures exercise the selected
credential/connect recipe without implementing a competing OAuth refresh owner.
The third personal live probe passed the bounded adapter criteria. Four physical
client journeys include two failures, jitter/crackling in the third and an
operator-reported smooth reply in the fourth. The scoped first-Mac journey is
delivered; its qualification limits are recorded below.

### Scope restraint

Implement only the same-Mac Start/PTT/interrupt/End journey and truthful Core
outcomes. Use existing modules and fixed native choices before adding abstractions.
No LAN client support, discovery, pairing UI, dynamic capabilities, live source
handover, durable history, generalized result queries or speculative worker
framework is required. New abstractions need a concrete acceptance case in this
spec; possible future clients alone are not justification. Keep existing
Windows/local/Grok behavior intact.

## Acceptance scenarios and verification

All rows are required implementation acceptance evidence, not claims that current tests
cover the new service. Use deterministic client/provider fixtures, simulated Core and
fault injection first; real devices/provider qualification is a separate authorized run.

| Scenario | Required observable result | Requirements |
| --- | --- | --- |
| Frontend with no local Core, occupied local Core ports or remote Core | Visible client/session controls; no local runtime/DCS startup or implicit Rio supervision; unavailable-service recovery in Frontend | NC-01, NC-08 |
| Native v2 Frontend End or quit | Local media releases and the old operation closes. External Rio and Core keep running. A fresh attachment starts with its own session authority. | NC-05, NC-08 |
| Launch, connect, Ready, Start, End, fresh Start | Useful unavailable-service recovery; Ready captures nothing; no duplicate session; fresh generation without process surgery | NC-01, NC-05, NC-07 |
| Second client, stale attachment, wrong socket permissions/owner, incompatible version | Explicit rejection; no unauthorized input, output ownership or tool dispatch | NC-02 |
| Duplicate release, noncontiguous media, missing final frame, empty input, held PTT | At most one complete commit; bounded abort/idle; no partial or replayed turn | NC-03 |
| Provider unavailable after Start, then ready within the same operation | At phone width, provider guidance and End remain available while PTT is disabled. PTT becomes available after recovery with one Start and an explicit press. Verify with the [conversation host browser fixture](../../desktop/e2e/preview-specs/conversation-host.browser.ts). | NC-01, NC-07 |
| Interrupt during audio, queued proposal and provider completion | Last audible output stops; old events cannot resume it or admit a tool; new lease remains intact | NC-04, NC-05 |
| End/lease expiry immediately before dispatch | Zero dispatches from closed operation, even for already queued proposals | NC-05 |
| End/interrupt immediately after dispatch | Observed result retained truthfully, no undo and no resumed speech | NC-06 |
| Action timeout, correlation expiry, ledger expiry, process restart | Unknown or expired/not-retained is explicit; no invented success or automatic replay | NC-06, NC-07 |
| Half-open connection, provider replacement | Detection and cleanup satisfy declared bounds; stale media/tools rejected; resources released | NC-05, NC-07 |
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

### Qualification record (2026-10-05)

The following record qualifies the scoped simulated-Core baseline. Core-free
General uses the same native lifecycle but has a separate
[qualification boundary](general-voice-chat.md#qualification-boundary); General
software fixtures and physical observations must not inherit this record's
simulated-Core result.

The first source revision was `e9b8b801f9c64ce91ad82b78ad15782ed8190d9c`
on Apple Silicon macOS 26.6.2 (25G83). Node was 26.10.0, npm 12.2.0,
Cargo 1.99.0, and the Rio lockfile installed TypeScript 5.9.3, Vitest
4.1.11, ws 8.21.0 and ts-node 10.9.2. The available device inventory
listed only default MacBook Air Microphone and MacBook Air Speakers, each
at 48 kHz; no headset was listed. No microphone capture or speaker playback
was activated. The selected route was `openai-personal` with profile
`gpt-realtime-2.1` / `marin` / `en` / `ptt` through the production credential
reader. [historical Rio's probe record](https://github.com/ryumiel/kiki/blob/13d9c8026c0ac7c19279d824a5d889c29000d86e/rio/README.md#live-openai-compatibility-probe)
owns the fixed synthetic input, invocation and safe results. The first
attempt failed at stage `tool`, with zero accepted tools and zero counted
audio samples. Its safe report predates wire-event diagnostics, so raw
arrival and the cause remain unknown. The second attempt used source revision
`fb3a549a92ac2a7b368dfac05e12f54f553dd3a0` with the same route,
profile, fixture, platform, device inventory and installed versions. It
also failed at stage `tool`: one response was created and one wire audio
delta arrived, but zero tool items were completed before the local probe
rejected audio before the required tool-result continuation. It accepted
zero tools and counted zero audio samples. The second report observed no
provider error event or socket error before cleanup; it does not explain
why audio arrived or prove a tool item could never follow. Neither attempt
establishes a Core action, continuation or audible result.

Both earlier live failures stopped their planned physical journeys at the
prerequisite, with zero physical or acoustic trials at those revisions. A
third, separately authorized adapter invocation on 2026-10-05 (Asia/Seoul) at
`8eb04bd30ee47645c7d04deff12f2b369a45c5ab` passed with the same personal
route, profile and fixed fixture. It observed one expected synthetic tool/result
continuation, separately discarded initial and continuation audio, cancellation,
zero-playback reconciliation and disconnect. [historical Rio's probe record](https://github.com/ryumiel/kiki/blob/13d9c8026c0ac7c19279d824a5d889c29000d86e/rio/README.md#live-openai-compatibility-probe)
owns its counts and safe report. This device-free adapter pass establishes
neither Core execution nor physical playback; all probe elapsed times are total
run duration, not acoustic stop latency.

A separately authorized physical journey on the same date and source revision
used the actual Tauri Rust client, production Rio with OpenAI, and authenticated
simulated Core. The selected defaults were `coreaudio:BuiltInMicrophoneDevice`
(MacBook Air Microphone, 48 kHz mono) and `coreaudio:BuiltInSpeakerDevice`
(MacBook Air Speakers, 48 kHz stereo). Before Start, the screenshot showed Rio,
authorization, input, output and Core ready, with the operation idle and PTT
disabled. The operator reported pressing PTT, seeing a new window, speaking a
Texaco refueling request and releasing PTT. The window identity and microphone
consent are unknown. The guided limit was at most 120 seconds, two operations
and three utterances; actual elapsed time and operation count were not confirmed,
so measured compliance with those limits is not established.

The final screenshot showed the operation idle, provider/input/output
unavailable, Start/PTT disabled, and “Device cleanup failed; restart Kiki”.
Rio remained authorized/ready and Core actions ready. A partial provider
transcript was visible and three Observed actions entries showed `not_retained`.
These observations establish one failed operator physical journey and no
successful physical qualification. Audible playback, tool completion/execution,
the End sequence and a fresh Start are unconfirmed. The failure cause remains
unknown: the local End path can emit that recovery label when media is not ready
after End, including after an earlier fault; the label alone does not identify
cleanup as the originating fault.

With live elapsed time unknown, the coordinator identity-checked and terminated
only the owned desktop process with SIGTERM. External Rio/Core survived that
exit; this is a cleanup observation, not a normal UI quit pass. The coordinator
then sent SIGINT only to owned Rio/Core processes and verified their processes,
ports and socket were gone.

A second, separately authorized physical journey on the same date used source
revision `ce7cfa21fd80c51fe6d3c40555321b3e02170fa1` with a rebuilt normal
`Kiki.app` bundle (Tauri desktop), whose packaged microphone purpose string was
verified. It used production Rio with the same personal route/profile,
authenticated simulated Core and selected built-in microphone and speakers. It failed after one
operation and one observed capture admission/release. The conservative elapsed
upper bound was 71.1 seconds, within the 120-second guided limit; no second Start
was attempted. The operator reported no audible reply, new window or microphone
permission prompt. A partial provider transcript and `Outcomes: not_retained`
were visible; neither confirms a Core action or audible playback.

Fixed phase records showed capture admission, worker and release results
`complete`, with capture release pause, join and listener removal `complete`.
The playback monitor result was `Timing` / `failed`; its exact failing timing
predicate remains unknown. Playback monitor pause, teardown join and listener
removal logged `complete`. Later playback control and teardown route results
were failures; these returned results are distinct from the observed cleanup
operations. The UI subsequently showed “output sequence failed”, then after End
“Device cleanup failed; restart Kiki”. These observations do not establish the
first cause or prove that actual pause, join or listener cleanup failed.

The second journey ended with a normal desktop Cmd+Q quit, confirmed by the
desktop process being absent. External Core/Rio survived independently; the
coordinator then requested SIGINT only for owned Core/Rio processes and verified
owned processes, ports and socket were absent.

A separately authorized, output-only local diagnostic at the same `ce7cfa21`
source used temporary test-only instrumentation through the production
`PlaybackSession`, CPAL and CoreAudio timing path with the built-in 48 kHz stereo
output. It supplied zero-valued samples and used no microphone, provider,
authentication, Core or Rio. One run exited on its own with status 101 within a
0.771-second process lifetime, without a supervisor kill; the driver ran for
64 ms. At `poll_checked`, the device sample value regressed from 61,252,320,452
to 3,556,180,023 while host time advanced 51,617,125 ns, accounting stayed
unchanged and the sample rate remained 48,000. This identified a sample-regression
`Timing` failure in that diagnostic; it does not establish the exact failure of
physical attempt two. The owned process was verified absent, and temporary source
instrumentation was restored byte-for-byte to HEAD. This was a local diagnostic,
with no audible or acoustic qualification claim.

Separate source review of [playback teardown](../../crates/kiki-desktop/src/native_media.rs)
and the [output route listener](../../crates/kiki-desktop/src/native_media/timing.rs)
shows that successful listener `finish` sets `registered` false. A subsequent
route `check` in repeated teardown then returns `Device`, even though listener
removal succeeded. This establishes a way for the returned cleanup category to
be misleading; it does not attribute every observed cleanup-category failure to
that sequence.

One separately authorized corrected output-only diagnostic at source revision
`ed5c625b91d2df8a96ed4a0e1095e74281c3cfe3` passed through the same production
playback path with zero-valued samples and the default built-in 48 kHz stereo
output. It used no microphone, provider, authentication, Core or Rio. The process
exited with status 0 in 1.161 seconds, without a supervisor kill; the driver ran
for 287 ms. Runtime snapshots showed no startup sample baseline and a zero
delivery cursor, followed by an observed baseline and a valid later sample.
Source review of [playback step](../../crates/kiki-desktop/src/native_media.rs)
establishes that delivery observation precedes the clock query; the snapshots
alone do not prove that causal ordering. Completion recorded 4,800 wire samples
received, submitted and rendered, 9,600 device frames generated and delivered,
and final count 4,800. Explicit cleanup recorded no error category, stream and
monitor absent, and `cleanup_fault` false; Drop returned and the owned process
was verified absent. The temporary driver was restored exactly to the reviewed
source revision. This diagnostic establishes neither audible/acoustic
qualification nor that physical attempt two is fixed.

A third, separately authorized physical journey used source revision
`5531691f426420e73212f446a39c9446b0a39c9c` with the normal `Kiki.app`
bundle, production Rio personal route/profile, authenticated simulated Core and
the same built-in devices. It used one operation and one observed capture
admission/release. The conservative pre-Start to post-End observation bound was
107.9 seconds; no second Start, interruption timing or acoustic measurement was
attempted. The operator heard a reply with jitter/crackling. A buffer problem was
an operator hypothesis, not a verified cause. The UI showed
`COMMS.TANKER_REQUEST_REFUEL: EXECUTED`. The fresh isolated Core log contained
exactly one simulated execution of `COMMS.TANKER_REQUEST_REFUEL`, and Rio recorded
sending the matching intent. Together these corroborate an in-memory simulated
Core action; they establish neither real DCS execution nor exact trace correlation.

After End, the operation was idle, the provider unavailable and both devices
ready. Capture admission/release and actual capture/playback pause, join and
listener removal logged `complete`; no `Timing` phase failure was observed.
Repeated teardown route results reported `Device` failures, distinct from the
completed actual cleanup operations. CUA Cmd+Q reported “App quit”, but the bounded
preparation supervisor expired after 300 seconds during post-End handling. All
owned processes were already absent at the post-quit check, so external service
survival and attribution of exit solely to GUI quit were not established. No
manual SIGINT was sent. The supervisor recorded Core, Rio and desktop exit codes
0; owned processes, ports and socket were verified absent.

A fourth, explicitly operator-approved physical journey on 2026-10-06
(Asia/Seoul) used source revision `db54ad48cd6b668105041e63bce0b8979e0fea78`
with a normal rebuilt `Kiki.app`, unchanged production personal route/profile and
the same built-in microphone and speakers. It used two operations and one
observed capture admission/release. The conservative approval-to-post-GUI-quit
observation bound was 106.4 seconds. The operator reported “Smooth reply”. The UI
showed `COMMS.TANKER_REQUEST_REFUEL: EXECUTED`, corroborated by exactly one
simulated Core execution of that intent; this was an in-memory simulated action,
not DCS execution.

The first End left the operation idle with devices and Core ready. A fresh second
Start became active with the provider ready and PTT available, then End returned
to ready without another utterance. Actual capture/playback pause, join and
listener removal logged `complete`, with no `Timing` failure observed. Two known
repeated-teardown route results reported `Device` failures, distinct from actual
cleanup; no UI cleanup fault was observed. CUA Cmd+Q produced a normal desktop
exit: desktop was absent while independent Core/Rio were alive, verified before
the supervisor bound. The coordinator then requested owned-process cleanup. All
three processes exited with status 0, and owned processes, ports and socket were
verified absent, with no deadline overlap.

An earlier pre-Start preparation expired while the machine was locked, without
operator approval or an attempt; it is excluded from the physical journey count.
The available device inventory listed no headset; no new inventory was taken for
this journey. The smooth reply establishes an operator observation during normal
built-in-speaker use, without establishing echo handling or headset qualification.
No acoustic samples or interruption timing were measured.

The scoped first-Mac baseline covers the live adapter exchange (configuration,
versions, tool-result/audio continuation, cancellation and close) and the real
PTT → Core-validated simulated action → truthful audio/UI → End/fresh Start journey.
The recorded adapter pass and fourth physical journey establish that scoped baseline.
Acoustic last-sample timing and distributions, a broader fault campaign, and
separate headset/echo qualification are outside its acceptance gates. The broader
intended behavior and technical safeguards in this specification are unchanged;
unmeasured or untested behavior below remains an evidence limitation.

The current physical count is four journeys, without full qualification of the
broader intended behavior, with zero measured acoustic trials; latency distributions and targets are unavailable. Fast or interrupted
audible output, device
route changes, unavailable-service timing and credential revocation remain
unqualified live. Headset and echo handling remain separately unqualified;
no headset, DCS, LAN or WebRTC qualification is established. Existing software
tests exercise bounded stopping and fault paths but cannot establish the last
audible sample. A simulated Core result must be identified as simulated execution
rather than a DCS effect; the third and fourth journeys corroborated in-memory
simulated Core actions, while any DCS effect remains unconfirmed in this record. An authentication
rejection can substantiate failure only; it cannot count as tool or playback
success. These broader limitations do not block the scoped first-Mac baseline;
they do not establish complete NC-01–NC-08 qualification.

## Evidence pointers and agent context

| Evidence system and stable reference | Checked concern and result | Follow-up owner |
| --- | --- | --- |
| Git source: [historical provider interface](https://github.com/ryumiel/kiki/blob/13d9c8026c0ac7c19279d824a5d889c29000d86e/rio/src/conversation/provider.ts) | Inspected: optional identified native adapter events, input, cancellation and history reconciliation coexist with legacy provider callbacks | [Rio boundary](../arch/rio-boundary.md) |
| Git source: [historical session](https://github.com/ryumiel/kiki/blob/13d9c8026c0ac7c19279d824a5d889c29000d86e/rio/src/conversation/session.ts), [historical native session tests](https://github.com/ryumiel/kiki/blob/13d9c8026c0ac7c19279d824a5d889c29000d86e/rio/src/conversation/native-session.test.ts) | Inspected: operation admission, input/output accounting, identified retirement facts, pending-connect cancellation and independent bounded observed outcomes are implemented at the Rio session seam | Rio session implementation |
| Git source: [historical gateway](https://github.com/ryumiel/kiki/blob/13d9c8026c0ac7c19279d824a5d889c29000d86e/rio/src/transport/native-gateway.ts), [historical gateway tests](https://github.com/ryumiel/kiki/blob/13d9c8026c0ac7c19279d824a5d889c29000d86e/rio/src/transport/native-gateway.test.ts), [composition](https://github.com/ryumiel/kiki/blob/de4c4df59ae8e894c4ae7d4b8466cb3c50bc88fa/rio/src/index.ts), [historical actual-peer runner](https://github.com/ryumiel/kiki/blob/13d9c8026c0ac7c19279d824a5d889c29000d86e/rio/tests/sim/native-client.ts) | The offline runner exercises the Rust worker with production Rio and authenticated Core simulation, including production source selection; the scoped first-Mac journey is delivered; broader physical qualification remains limited | [Native-client IPC](../ipc/native-client.md) |
| Git tests: [historical control-loop simulation](https://github.com/ryumiel/kiki/blob/13d9c8026c0ac7c19279d824a5d889c29000d86e/rio/tests/sim/control-loop.ts) | Existing Core validation/fault fixture; not run as native-client qualification and does not prove NC-01–NC-08 | Rio/client integration verification |
| Git source: [desktop startup](../../crates/kiki-desktop/src/main.rs), [client worker](../../crates/kiki-desktop/src/client_transport.rs), [device owner](../../crates/kiki-desktop/src/native_media.rs) | Independent client composition skips local Core preflight and RuntimeWiring; software socket, admission, capture and measured playback tests exercise desktop ownership. The scoped first-Mac journey is delivered; broader physical qualification remains limited | [Desktop architecture boundaries](../../desktop/README.md#architecture-boundaries) |
| Repository decision: [ADR-021](../adr/conversation-provider-and-core-simulation.md) | Implemented ownership direction; the [local client IPC](../ipc/native-client.md) owns the current transport contract; broader deployment qualification remains limited | Rio adapter and runtime composition |

Preserve Core authority, existing Windows/local/Grok behavior and no replay in subsequent
work. Do not infer the new semantics from the current `native` capability or session
cancellation. Use the behavior requirements with their owning contracts; do not derive
wire schemas from prose examples. Before creating implementation issues, check the
proposed scope against these acceptance criteria and resolve the design questions needed
for that scope. Follow [the repository issue workflow](../../WORKFLOW.md#creating-an-issue)
to record evidence, acceptance criteria and any remaining blockers.
