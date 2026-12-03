# Local native client protocol

## Scope and authority

This is the implemented v2 boundary for one Kiki Rust/Tauri client and Rio on the
same Mac. Stateless Rio and desktop wire codecs, Rio's native session/provider seam,
private Rio gateway and independent desktop client transport are implemented.
The desktop Rust device component has bounded CPAL capture/playback and conservative
macOS timing. The direct provider adapter has local fake qualification and the
Rust worker/Rio gateway/Core simulation path has offline actual-peer qualification.
The bounded live adapter exchange and scoped built-in-device first-Mac journey
with simulated Core passed. The [spec qualification record](../specs/native-client-voice-session.md#qualification-record-2026-10-05)
owns that evidence and remaining physical, network and Windows/DCS limitations.
Rio remains Node/TypeScript;
Core retains cockpit validation and execution through the existing Core–Rio IPC.
The Unix endpoint currently supports macOS because startup requires a bounded
macOS ACL inspection; other platforms fail startup for that endpoint. Legacy Rio
source selection remains available on those platforms.

[Message schema](../../contracts/native-client.schema.json) owns directional JSON
shapes. [Profile](../../contracts/native-client-v2.json) owns shared version, audio and
wire-size limits, plus Unix-only transport/path settings. The schema, codecs,
mode, lifecycle and bounds described here are shared by Unix and TCP; the local
connection/trust section applies only to Unix. The
[remote guide](remote-client.md) owns TCP binding, access, setup and its separate
qualification record; local filesystem trust does not authenticate TCP peers.
[Behavior](../specs/native-client-voice-session.md)
owns pilot-visible requirements; [Rio architecture](../../rio/architecture.md)
owns provider/tool responsibilities. The schema and codec tests establish wire
compatibility; they do not establish runtime interaction behavior.

Runtime validation belongs to the code that admits a connection, command, audio
frame or tool dispatch. The Rio session uses a 10 s provider setup deadline,
5 s End cleanup wait, 20 s held-PTT deadline, 5 s uncommitted-input discard deadline,
30 s pending-response identity deadline, 30 s response generation deadline,
5 s playback-progress deadline,
5 s provider-history reconciliation deadline,
and 60 s settled-outcome retention. Unconfirmed setup/cleanup quarantines a new
Start. The direct provider adapter uses a 9 s aggregate setup deadline and 1 s
clear/cancel/truncate acknowledgement deadlines. The gateway's scheduling and
queue budgets are below; live provider and physical media paths must qualify against
these budgets. Do not add a separate lifecycle model or policy-validation service.

## WebView voice effects

The managed main WebView on macOS Rio Client and iOS invokes
`client_owned_effect({ request })`. The [desktop Rust DTOs](../../crates/kiki-desktop/src/client.rs)
own the command shapes.

| Request | Success |
| --- | --- |
| `{ "action": "reserve", "effect": "start" }` or `{ "action": "reserve", "effect": "press" }` | `{ "token": "..." }` |
| `{ "action": "begin", "token": "..." }` | JSON null after admission |
| `{ "action": "cleanup", "token": "..." }` | JSON null after confirmed retirement |

Reserve requires the current authenticated worker and acquires no media. Begin
uses that worker's live reservation. Cleanup before Begin retires the
reservation. A token cannot affect a later reservation or worker. Cleanup is
idempotent for retired tokens. During stopping, the first exact Cleanup waits
for the existing retirement outcome and concurrent duplicates report that
cleanup is pending, including during shutdown. Failure to confirm physical
cleanup prevents new capture until recovery.

The worker confirms local media release as well as any required peer
retirement. An exact peer-originated `input_aborted` supplies the peer
retirement fact. A locally initiated abort uses the matching peer
acknowledgment. Connect waits for transport retirement before replacing the
worker. Explicit End still uses the legacy command and the same physical owner.
The Rio wire format and timing budgets are unchanged.

## Paired Rio settings

The main client WebView invokes
`client_command_confirmation_default({ epoch, operation })` from Conversation
settings. Use the current attachment epoch from `connection_id`. The
`availability` action returns whether the active paired stream negotiated the
feature and finished conversation recovery. The `get` action returns the current boolean. The `set` action takes
a boolean `value` and returns the applied value on confirmation. A stale
attachment cannot change the setting. The WebView reads the current value when
the settings screen opens and offers a fresh read after an unconfirmed write.

See the [protected conversation protocol](rio-voice-v3.md#command-confirmation-default)
for the feature and authorization rules.

## Shared Rio activities

The Frontend observes the negotiated activity selection in its native client
snapshot. `client_activity` sends a List, Start, or End request on the
authenticated attachment using the displayed conversation and selection
revision. A paired observer uses this command while the current voice owner
keeps microphone input, PTT, and playback. **DCS 활동 종료** returns the shared
conversation to General without stopping the simulator or Integration.

See [shared activity selection](rio-voice-v3.md#shared-activity-selection)
for recovery and revision rules.

## Conversation mode reporting

The [native transport decision](../adr/native-client-transport.md) requires one
supported version shared by Rio and the client. The schema/profile implement v2
mode reporting for the [General requirements](../specs/general-voice-chat.md#gv-01--explicit-general-configuration).
The [Rio composition](../../rio/src/transport/native-source.ts) selects DCS by
default and supports explicit General or Training startup. The
[desktop client](../../desktop/README.md#rio-client-mode) projects the accepted
mode, marks General/Training Core actions not applicable, and preserves explicit voice
recovery. Protocol peer fixtures establish this client behavior; joined General
integration and physical qualification remain separate.

Rio alone selects mode. A successful dedicated `hello_reply` binds that mode to
the attachment before service authorization or device preparation. Each status
must carry the same mode. The schema rejects missing/unknown mode and inconsistent
Core applicability: DCS reports ready/unavailable; General/Training report not_applicable.
A changed valid mode ends the attachment. Loss clears known mode, applicability
and media authority; reconnect begins unknown and requires a fresh handshake.
Do not infer General or Training from absent Core or a local label. Core action readiness
remains independent of DCS voice Start.

Update both peers together. Version equality precedes primary or busy admission.
Mismatches close without admitting pipelined commands or allocating media/provider
resources. The client requires a correlated dedicated `hello_reply` with matching
profile version and valid mode; an ordinary reply cannot complete hello. Invalid
wire or incompatible handshake closes with guidance to update both peers. No
old-version support, negotiation, or fallback decoder is provided.

Training extends the v2 mode enum without changing media framing or profile
version. Existing v2 clients reject its unknown mode before device/media admission;
updated clients retain DCS/General v2 interoperability. Update both peers to use
Training. Its [behavior spec](../specs/radio-training.md) owns the drill and timing.
Rio's [Training adapter](../../rio/src/conversation/training-directed.ts) uses
provider-owned identities for Flight Instructor output and Host-local identities
for Role Voice Provider output, with the existing native playback lifecycle.
The Scenario Director provides startup/per-turn context and role dialogue; private
routing and grading are withheld from public speech and transcripts. One speaker
plays at a time. Measured client completion, not generation/tool completion, marks
a prompt heard. PTT cancels pending Director/synthesis work and active speech.
Provider history truncation applies only to Instructor output; local role items
are reconciled in Host state and never sent as provider item IDs. End/loss discards
both model conversations and pending role output.

## Local connection and trust

Use one Unix-domain stream socket at the profile's relative path under the same
absolute Kiki data directory in both processes. The Frontend voice route rejects relative
`KIKI_DATA_DIR` overrides and socket paths exceeding the profile's UTF-8 byte
limit, with guidance to select a shared, shorter absolute root. Do not silently
relocate the socket or fall back to a network endpoint.

The endpoint and its parent must be private to the current user: socket mode
0600 and private parent mode 0700. Path handling must prevent another local user
from replacing an ancestor or endpoint, including through symlinks or ACL-granted
write access. Reject unsafe paths rather than repairing another user's files.
An existing endpoint of any type, including a stale socket, refuses startup with
manual recovery guidance. Root and malicious processes running as
the same user are outside this isolation boundary.

Rio's gateway validates existing ancestors, including macOS ACLs, then creates
missing current-user private directories with mode 0700. Existing private-chain
directories must already be current-user owned 0700. The socket is mode 0600.
Rio's gateway owns exclusive endpoint creation and cleanup. Concurrent starts
cannot unlink a live service's socket; the client never removes it. Startup
refuses a preexisting path, and cleanup checks the bound socket and created
directory identities before removal. Concurrent-process tests exercise this refusal.
Path permissions provide local authentication; no pairing, reusable token,
discovery or LAN listener is required.

Accept one client attachment. Reject a second without disrupting the first.
At most four secondary rejection sockets wait for a valid hello or their five-second
deadline; further attempts close immediately. Gateway shutdown destroys all
pending rejection sockets.
Loss of the owning attachment ends voice authority. Reattachment may recover an
idle view and retained outcomes, but only explicit Start creates new authority.

## Framing and bounded delivery

Use UTF-8 NDJSON with one JSON object per LF-terminated line. Enforce the profile's
line byte cap, including the terminating LF, while receiving and before unbounded
allocation. Validate messages
against the receiving direction and reject malformed or wrong-direction messages.
Wire strings contain Unicode scalar values only: reject unpaired surrogate
escapes as well as invalid UTF-8. A leading UTF-8 BOM is invalid JSON here;
an interior U+FEFF in a string remains valid. Directional serializers accept
ordinary objects, null-prototype records and ordinary arrays as data. They
reject accessors on enumerable or schema-named fields, serialization hooks and
custom prototypes without invoking them. They also reject proxies at every
visited object before inspecting their target or invoking traps. Unknown
nonenumerable properties are outside the wire data; the serializer validates
and emits the same bounded snapshot of enumerable fields. A rejected send
produces no wire bytes; a rejected receive clears its partial line and makes
that decoder terminal without delivering the rejected message.
Hello precedes other commands. Its envelope accepts bounded positive integer
versions; Rio supports only the profile version. For a valid hello with an
unsupported version, send a correlated `hello_reply` with result `invalid`, the supported
profile version, selected mode and reason `unsupported_version`, then close without admitting other
commands. The client surfaces incompatibility rather than generic connection
loss. Malformed envelopes remain protocol errors that close the attachment and
revoke its operation.

Audio is mono PCM16LE at the profile rate, in short frames bounded by
`max_frame_samples`. `kiki-pcm-base64` requires nonempty canonical base64 whose
decoded length is even and within the frame bound: use the codec, check the byte
length and compare its re-encoding. Sample positions count PCM samples, not bytes
or device-rate frames, starting at zero for each utterance/output.

Input frames must be contiguous and release must follow all input it commits;
its final count must match what Rio received. Gaps, overflow or incomplete input
abort the utterance rather than committing a partial turn. Apply the profile's
cumulative input cap before provider append. Never wrap sample counters.

Both consumers need bounded queues and loss detection. Rio's writer keeps one FIFO
for media and control and counts queued plus Node-owned pending bytes: at most
512 KiB total, of which media may use at most 384 KiB and control 128 KiB.
Socket backpressure stops further writes until drain; five seconds blocked closes
the attachment. It purges unsent old output frames/completion on retirement;
already written bytes require identity fencing by the client. More than 120,000
accepted unplayed PCM samples ends the current operation with an output failure.
Slow media cannot defer End's synchronous revocation.

The Rust client validates the absolute socket path, existing ancestor owner and
mode, socket owner and mode, and bounded macOS ACL output before connecting or
sending hello. It never creates or removes the endpoint. The worker waits for
the matching accepted hello before reporting authorization or sending device
readiness. Its writer counts queued and partly written bytes within the same
512 KiB total, 384 KiB media and 128 KiB control limits, reserving 256 control
bytes for End. End uses a separate one-slot admission channel and stops local
media before waiting for Rio. Wholly unsent retired lines are purged; any
partly written line finishes before End to keep the NDJSON stream parseable.
Five seconds without write progress closes the attachment. The client sends a
heartbeat each second and closes after five seconds without a valid incoming
message.

## Commands and operation ownership

Request IDs correlate commands with terminal replies; an outcomes query returns
an `outcomes_snapshot`. IDs are strictly increasing positive i32 within an
attachment; they may skip, but cannot repeat or wrap. Replay or out-of-order
requests close the attachment. At most 15 non-End control completions can be
pending, reserving a sixteenth place for End. One Start and one press
reconciliation may be pending. Do not replay commands automatically after
a lost reply. The gateway owns admission and completion, including cancellation
of pending queries without inventing replies outside their declared shape.
An outcomes query at the control admission threshold still returns an
`outcomes_snapshot`; if a completion cannot fit, the attachment closes.

Hello and media readiness precede Start. Readiness means devices are usable;
it does not start capture. A new Start allocates a random 128-bit operation ID
and succeeds only after provider configuration acknowledgement. Start while
active returns the current operation without reopening credentials or a provider.
Failed setup leaves no usable voice authority and reports recovery guidance.

End revokes input, output and tool admission before asynchronous cleanup. A null
operation ID targets this connection's pending Start or current operation, so
cancellation works before Start returns an ID. Late callbacks cannot revive an
ended operation. Repeated End is harmless; a stale identity cannot cancel another
operation. While one End cleanup is pending, further Ends receive `busy` with
`end_pending` and do not start more cleanup work. A new Start must not overlap
unfinished provider cleanup. The gateway retains at most 128 operation IDs on
one attachment for routing late outcomes. An ended ID leaves that routing set
60 s after the operation ends; at capacity a fresh Start receives `capacity` with
`outcome_history_capacity` until a retained ID expires. The current operation
remains usable at capacity.
At the Rio session seam, cancellation starts provider disconnect while connect
is pending. Rio keeps the source quarantined until late connect settles and
any resulting allocation is disconnected. The gateway still owns wire replies
and status.

Rio keeps a closed operation fenced until its actual input discard, response
cancellation and history reconciliation settle alongside provider cleanup. The
five-second caller deadlines can return before that work settles; a failed
confirmation keeps fresh Start quarantined.

PTT is admitted only in a ready operation. Utterance and output identities must
not be reused within an operation. No input is sent before press acknowledgement;
release submits at most one nonempty turn. Abort, device loss and finite held-PTT
timeout discard uncommitted input. No continuous capture or pre-roll is required.
The session's identified abort entry checks both operation and utterance before
discarding. It reports an `input_aborted` fact only for a retired current lease;
stale aborts cannot affect a newer utterance.

Rio selects one voice route at startup using the
[deployment matrix](../arch/rio-boundary.md#deployment-and-resource-matrix).
Kiki Frontend voice allocates no Integration PCM listener/output or Core audio
socket. Local client wire messages and PCM encoding are independent of route selection.
Independent Windows local fast-lane actions remain available.

Status communicates current readiness and activity, not inferred success from a
previous reply. Rio sends the successful hello reply before initial status.
It reports `unavailable` without a healthy operation, `connecting` during Start,
and `ready` for a current operation. Core is `ready` only with authenticated
control and synchronized state. `input_active` means an admitted press;
`output_active` means identified accepted audio still pending playback or abort,
independent of provider generation. A status without an operation claims neither.
Rio updates status on readiness, Start begin/result, press/release/abort, first
audio, output completion, playback progress/terminal, operation retirement and
Core changes. A one-second heartbeat/poll also refreshes status. Every valid
received message refreshes the five-second liveness window; hello has the same
five-second deadline. Transport expiry revokes the attachment and current voice
operation before cleanup waits. The client also sends heartbeat every second
and applies the five-second server silence window.

The Rio session's 10 s setup budget begins when Start is admitted; provider
setup has its own 9 s entry budget. Compatible client deadlines begin when each
request is queued: Start 12 s, End 7 s, press 12 s, other commands 2 s. On a
Start or press timeout, the client closes the attachment, stops media, and does
not replay the uncertain command. End and disconnect revoke authority before
waiting for the session's bounded cleanup. A late reply or callback cannot
restore an earlier attachment.

## Output and interruption

For each current output, `output_audio.start_sample` begins at zero and must equal
the end of the preceding accepted frame. `output_done` follows all those frames,
and its `final_samples` must equal the contiguous received count. A gap, overlap,
duplicate frame or mismatched final count stops and flushes that output; never
report it complete or continue playback across the discontinuity. Rust sends
`playback` with state `aborted`, the affected identities and its highest contiguous
conservatively rendered position, excluding discarded or merely queued samples
(zero if none were rendered). It discards subsequent frames/completions for that
retired output. Rio retires the response, cancels generation and reconciles history
using that cursor before admitting successor input; unreliable reconciliation
ends the operation. Already-retired output events are simply discarded.
The session reports an internal identified `output_abort` fact when accepted
output is retired abnormally, including the five-second unplayed backlog bound.
It revokes response and output authority before notifying the observer. Normal
played completion remains separate, and a response without accepted audio has
no output identity. Operation closure also reports an identified ended fact;
provider loss reports unavailable through the existing health observer. The
gateway maps those facts to `input_aborted`, `output_abort` and status after
purging unsent media for the retired output. The session seam itself does not
publish them on the wire.

Rio maps output identities to provider items. `output_done` means generation and
transmission of that output have finished; provider response-generation completion is
an independent identified event inside Rio. The adapter confirms an audio item/content
identity and final sample count before paced delivery can finish; Rio keeps that
expected output separately from the client output created by actual frames.
A response with no accepted audio has
no output identity and sends no `output_done`. The session observer forwards
`output_done` only once after all accepted frames and an exact final count. It does
not mean audio has been heard. Rust reports
conservative rendered positions in the wire sample timebase, with complete only
after playback drains. Queued samples must not be reported as heard. The device
implementation owns resampling, buffering measurement and progress reporting.

The desktop device component enumerates selected CPAL device IDs and usable
formats without opening an input stream at Ready. Only a successful utterance
admission starts its input stream. The audio callback transfers at most 8,192
raw samples per chunk through a preallocated 16-packet SPSC ring. A worker mixes
channels and resamples to the profile's 24 kHz PCM16 mono. Complete frames pass
through a bounded converted-frame queue to the socket worker while PTT is held.
The converter retains its resampling history across drains. Release stops the
input stream, joins and drains the worker, and emits one final tail. The socket
worker sends the release command with the exact contiguous sample count only
after queueing all preceding audio in wire order. Callback loss, conversion
failure, queue overflow or the profile input cap aborts the utterance without a
successful partial count. Streaming input does not authorize provisional output:
Training still requires final transcript confirmation and its existing turn and
playback admission checks.
Selected-input CoreAudio alive, rate and input-stream configuration changes
invalidate the capture through a process-lifetime revision listener. The worker
checks that revision within 50 ms; release also checks the selected UID and
configuration before it can succeed. Listener registration or removal failure
revokes device readiness.

For output, the desktop device owner admits identified, contiguous wire frames
and final counts before queueing. Pending plus submitted audio is limited to
48,000 wire samples, with at most 256 delivery ranges. The CPAL output
callback consumes preconverted device frames from a bounded ring and transfers
primitive delivery records through a separate 256-entry ring. Neither audio
callback allocates, blocks or queries device properties. Submitted samples are
not marked rendered. On macOS, each submitted range is assigned a conservative
deadline
from the callback host timestamp, callback buffer duration, CoreAudio buffer
size, device latency, safety offset and maximum output-stream latency. Polling
checks the selected UID, alive state, sample rate, output stream set, those
latencies and the device host clock before advancing a contiguous 24 kHz cursor.
A system-default-output listener is installed before stream construction. Its
notification revision and the current default device are checked before and
after activation and around each accounting update. A changed default route,
including a change away and back, invalidates playback even if the originally
selected device still reports unchanged accounting. The callback uses only the
atomic revision to silence stale output; native route queries run off the
callback. Unknown route identity or listener setup/removal failure revokes
readiness and requires a fresh device owner.
Rounding and a complete-range rule can delay progress, never advance it beyond
measured delivery. A matching final count completes only after all pending audio
and measured ranges drain; empty output can complete at zero.

The output callback counts missing device frames after startup admission and
before the final count is published. Startup reserve and final tail silence are
excluded. Control threads report cumulative starvation events and frames with
the device rate; the callback never formats or logs telemetry. These local
diagnostics do not change wire playback acknowledgements or prove acoustic
quality. A continuous cursor can still include audible gaps, so latency tests
must inspect starvation separately from successful completion.

The device component checks progress and current CoreAudio accounting every
50 ms while output is active, and exposes the latest measured result to its
caller. A two-second interval without measurable progress, unknown or
changed accounting, clock regression, device error, sequence failure or overflow
revokes readiness and stops/flushes the affected output. Interruption fences
callbacks, drops the stream and returns the last conservative cursor before
later data can resume it. Retired IDs stay suppressed within the operation; at
256 retired IDs, a fresh operation is required. These are software timing bounds,
not acoustic device qualification. The native-client worker consumes measured
progress for identified wire reports and sends complete only after measured
drain and successful normal output cleanup.

Press during output and End stop local playback promptly. Rio retires old response
authority before successor input or further tool dispatch, and reconciles provider
history using the played position. Stale frames and completions cannot revive old
speech. If playback position or reconciliation is unreliable, end the operation
and require fresh Start. Device change revokes readiness until re-established.
An audio item identified during cancellation or in its terminal response can be
truncated to the conservative played position, including zero before any client
frame. Unknown or ambiguous provider history requires closing the operation.
Rio retains up to 128 admitted provider response IDs per operation, including
completed and interrupted responses. Reusing one is rejected; reaching the limit
ends the operation before another response can be admitted.

The provider adapter must test realistic output bursts, blocked playback and
interruption through its actual path. The desktop device tests cover bounded
capture, output queues and conservative measured progress without claiming
physical playback qualification.
Transcript text is bounded display content, not execution evidence or durable
history. The schema permits an optional Training display role on Rio speech.
The Training adapter supplies Tower attribution for Role Voice Provider output
and Instructor attribution for Flight Instructor output, including forwarded
provider transcripts. Pilot events omit it. Session admission and the desktop
require Training mode for a present role; invalid role data follows the existing
invalid-event path before projection. An absent role remains valid and displays
the generic speaker. Display attribution never grants turn or audio authority.

This optional field extends v2 without changing its media profile. Deploy updated
Rio and desktop peers together: older strict clients reject role-bearing
transcripts. There is no negotiation or fallback decoder.

The Rust client snapshot includes a display-only `device_names` map from admitted
audio device IDs to system-provided names. Selection commands still use the IDs;
a missing name falls back to the ID and does not change readiness.

The Rust client snapshot projects admitted messages as structured entries with
resolved role, text and a worker-lifetime opaque ID. IDs distinguish identical
text and remain stable while retained; they are presentation anchors, not
provider identities. Transcript text is cumulative; provider deltas are normalized
before forwarding. Partial events update the current same-role entry in place,
and the final event completes that entry. A role change, matched successful PTT admission or operation
retirement ends that update sequence. Queued and denied PTT presses preserve the
pending message. Identical completed utterances remain separate
messages. The buffer retains 128 messages in arrival order. Disconnect clears it. The desktop owns
scrolling and presentation as described in the [client guide](../../desktop/README.md#rio-client-mode).

## Required schema formats

Register the schema's named formats as assertions; unknown formats must fail
validator setup. `kiki-hex-id` means exactly 16 bytes encoded as 32 lowercase hex
characters: decode with the language's hex codec, check byte length, then require
exact equality with its lowercase re-encoding. `kiki-safe-text` permits only ASCII
letters, digits and the literal characters `_`, `.`, `:`, space, `/`, `-`; use a
character allowlist, with length bounds supplied by the schema. The PCM format is
defined under [framing](#framing-and-bounded-delivery). These checks need no
handwritten regular expressions. The committed Node format registrations and
fixtures exercise these rules; future Rust consumers must pass the same fixtures.

## Observed outcomes

Rio keeps a bounded in-memory map of actually observed Core results. Reserve room
before dispatch; if capacity is unavailable, do not dispatch an untrackable action.
An in-flight reservation is internal and is neither emitted as an outcome nor
included in snapshots. Publish `queued`, `executed` or `rejected` on an observed Core result,
preserving queue admission separately from synchronous completion,
or `unknown` when timeout, connection loss or lost correlation prevents observing
the result. End alone does not settle a dispatched action; its reservation remains
until the existing correlation path settles it. A snapshot with no settled records
returns `not_retained`, which does not assert that no action is still in flight.
Records preserve operation, trace and validated intent identity. The implemented Rio
session reserves the profile's 128 slots including in-flight and unknown work,
and expires settled records after 60 s without evicting live reservations. Already-dispatched
Core actions can finish after End; End cannot undo them. Only results within the
existing Core correlation window update their outcomes. There is no persistence,
cross-restart recovery or automatic action replay.
The settled-record expiry timer does not by itself keep Rio running after End.

Snapshots contain only records for the requested operation, with unique trace IDs.
`retained` has at least one record; `not_retained` has none and covers empty,
expired, unknown operations and restart. Keep queued, executed, rejected and unknown
results distinct. The session's retention and capacity are stated above;
the gateway must serialize snapshots within the wire limits. Reasons are bounded
sanitized codes or summaries, never raw payloads or credentials.

## Payload examples and sequence

These are schema-valid v2 examples, not captured runtime traffic. Each object is
one UTF-8 line followed by LF on the socket; formatting below is for readability.
The schema remains authoritative. This abbreviated sequence assumes valid local
socket permissions and omits heartbeats and status notifications.

### Connect

Client sends hello; Rio accepts the version with the matching request ID.

```json
{"type":"hello","request_id":1,"version":2}
```

```json
{"type":"hello_reply","request_id":1,"version":2,"result":"ok","mode":"dcs","reason":"version_accepted"}
```

The accepted DCS attachment reports Core action readiness separately:

```json
{"type":"status","mode":"dcs","provider":"unavailable","core":"unavailable","operation_id":null,"input_active":false,"output_active":false,"reason":"connected"}
```

A General contract representation instead binds General in hello and status:

```json
{"type":"hello_reply","request_id":1,"version":2,"result":"ok","mode":"general","reason":"version_accepted"}
```

```json
{"type":"status","mode":"general","provider":"unavailable","core":"not_applicable","operation_id":null,"input_active":false,"output_active":false,"reason":"connected"}
```

These examples describe the contract. Explicit General startup is owned by
[Rio composition](../../rio/src/transport/native-source.ts); they do not establish
desktop or physical General qualification.

### Complete input

After successful media_ready and Start commands, Rio's Start reply supplies
operation `0123456789abcdef0123456789abcdef`. Client sends ptt_press for utterance
1 and waits for its successful reply before capture transmission. For a tiny
two-sample example, the ordered input then ends with an exact final count:

```json
{"type":"input_audio","operation_id":"0123456789abcdef0123456789abcdef","utterance_id":1,"start_sample":0,"pcm_base64":"AAAAAA=="}
```

```json
{"type":"ptt_release","request_id":5,"operation_id":"0123456789abcdef0123456789abcdef","utterance_id":1,"final_samples":2}
```

Here media_ready, Start and ptt_press used request IDs 2, 3 and 4. The base64 value
decodes to two zero PCM16 samples. A final count of 3 would remain schema-valid
but fail stateful validation and abort the utterance; it must not commit partial input.

### Report playback

After a complete output has actually drained to the device, Rust can report
its final rendered position. Generation alone cannot authorize this report.

```json
{"type":"playback","operation_id":"0123456789abcdef0123456789abcdef","output_id":1,"played_samples":480,"state":"complete"}
```

### Cancel pending Start

Independently, if the user cancels while the Start with request ID 3 is still
pending, End can target the connection before an operation ID has been returned:

```json
{"type":"end","request_id":4,"operation_id":null}
```

Rio acknowledges this End and fences any delayed Start completion. This cancellation
example is an alternative flow, not another command in the earlier request sequence.

## Verification

`npm run validate:contracts` compiles the directional schema with its
required formats, checks positive/negative fixtures and basic wire-profile
consistency. The line cap must be a positive safe integer, and each positive
fixture serialized as compact UTF-8 JSON plus LF must fit it. Maximum-payload and
allocation enforcement tests belong to the production codecs. It does not validate scheduling, lifecycle correctness or security
of a running service.

The production wire codecs are `rio/src/transport/native-client.ts` and
`crates/kiki-desktop/src/native_client.rs`. Each accepts a receiving direction,
incremental bytes and a per-message callback, and exposes a separate directional
serializer. Decoder failure is terminal; callers create a new decoder for a new
attachment. `finish` rejects an unterminated line. The codecs retain at most one
bounded partial line, validate before callback delivery, and return either one
complete bounded LF-terminated line or an error from serialization. They load
the committed schema and profile and check required formats; neither codec
opens a connection or maintains session state.

Run `npm run test:shared-fixtures -- rio/src/transport/native-client.test.ts` and
`cargo test -p kiki-desktop native_client::tests` for actual codec fixture,
framing and serialization checks. These tests qualify wire behavior only;
admission, provider and device behavior belongs to the runtime consumers.

Implementation tests belong beside the production boundary they exercise:

- Gateway: framing, local path/endpoint ownership, command admission, status and
  cancellation under transport loss, concurrent starts and saturation.
- Session: End and interruption around actual Core dispatch, late callbacks,
  input completion and retained outcomes after End.
- Provider adapter: safe credential access, bounded setup, expiry handling and
  cancellation of provider work.
- Rust client: device readiness, wire parsing, capture/playback and stale audio
  suppression, including device-backed playback measurements.

The desktop worker's Unix-socket tests exercise its production encoder,
decoder, command queue and attachment loop against a local fixture server.
They cover trust rejection before connection, hello and media readiness before
Start, complete audio frames received while PTT remains held, exact release,
pending-press empty release, queued deadline, and End under saturated media.
The device suite checks byte parity between incremental and whole-utterance
conversion across sample rates, bounded handoff overflow, measured drain,
interruption and cleanup faults without opening a physical device.

The explicitly invoked, ignored
[live desktop driver](../../crates/kiki-desktop/src/client_transport_live_training_driver.rs)
uses paced synthetic input through the capture callback and converter, and a
selected real CPAL output device. It does not open a physical microphone. Its
device-accounted first non-silent playback observation includes progress polling
delay; it is not acoustic onset or the first useful spoken instruction. Report
that scope separately from fixture playback and physical microphone journeys.

Shared fixtures establish message compatibility between consumers. Integration
qualification exercises those consumers together; it must not substitute a
second implementation of their state machine. Runtime-dependent wire changes
must update this guide, schema and affected consumers together.

Run `npm run test:legacy-offline-native` on Apple Silicon macOS for the
actual Rust worker, Rio gateway/session and authenticated simulated Core path.
The [Rio runbook](../../rio/README.md#offline-native-client-qualification)
maps its combined evidence separately from the owner tests above.
