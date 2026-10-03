# Local native client protocol

## Scope and authority

This is the intended v1 boundary for one Kiki Rust/Tauri client and Rio on the
same Mac. Stateless Rio and desktop wire codecs and independent desktop client
presentation are implemented. The desktop Rust device component now has
bounded CPAL capture/playback and conservative macOS timing; gateway, session,
provider and client transport integration remain future work. The desktop
displays the intended endpoint but does not attach to it. Rio remains Node/TypeScript;
Core retains cockpit validation and execution through the existing Core–Rio IPC.

[Message schema](../../contracts/native-client.schema.json) owns directional JSON
shapes. [Profile](../../contracts/native-client-v1.json) owns fixed transport,
audio and wire-size limits. [Behavior](../specs/native-client-voice-session.md)
owns pilot-visible requirements; [Rio architecture](../../rio/architecture.md)
owns provider/tool responsibilities. The schema and codec tests establish wire
compatibility; they do not establish runtime interaction behavior.

Runtime validation belongs to the code that admits a connection, command, audio
frame or tool dispatch. The gateway, session, provider adapter and Rust media
client must select and test their scheduling, timeouts and resource budgets while
implementing that behavior. Document the resulting shared semantics here in the
same changes. Do not add a separate lifecycle model or policy-validation service.

## Local connection and trust

Use one Unix-domain stream socket at the profile's relative path under the same
absolute Kiki data directory in both processes. Native mode rejects relative
`KIKI_DATA_DIR` overrides and socket paths exceeding the profile's UTF-8 byte
limit, with guidance to select a shared, shorter absolute root. Do not silently
relocate the socket or fall back to a network endpoint.

The endpoint and its parent must be private to the current user: socket mode
0600 and private parent mode 0700. Path handling must prevent another local user
from replacing an ancestor or endpoint, including through symlinks or ACL-granted
write access. Reject unsafe paths rather than repairing another user's files.
An existing endpoint must be a socket. Root and malicious processes running as
the same user are outside this isolation boundary.

Rio's gateway owns exclusive endpoint creation and cleanup. Concurrent starts
must not unlink a live service's socket; the client never removes it. Choose the
OS-backed ownership and safe filesystem operations in the gateway implementation
and test them against actual concurrent processes. Path permissions provide local
authentication; no pairing, reusable token, discovery or LAN listener is required.

Accept one client attachment. Reject a second without disrupting the first.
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
unsupported version, send a matching `reply` with result `invalid`, null
operation ID and reason `unsupported_version`, then close without admitting other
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

Both consumers need bounded queues and loss detection. Slow media must not prevent
End from revoking authority. The gateway and Rust writer must implement ordering
and cancellation together; separate priority queues are not a protocol requirement.
They must choose compatible request deadlines, including provider setup and reply
transit, and test saturation and timeout behavior through the real transport.

## Commands and operation ownership

Request IDs correlate commands with terminal replies; an outcomes query returns
an `outcomes_snapshot`. IDs must be unique within an attachment, fit the schema
and never wrap. No consecutive allocation, reserved terminal slot or generic
one-command scheduler is prescribed. Do not replay commands automatically after
a lost reply. The gateway owns admission and completion, including cancellation
of pending queries without inventing replies outside their declared shape.

Hello and media readiness precede Start. Readiness means devices are usable;
it does not start capture. A new Start allocates a random 128-bit operation ID
and succeeds only after provider configuration acknowledgement. Start while
active returns the current operation without reopening credentials or a provider.
Failed setup leaves no usable voice authority and reports recovery guidance.

End revokes input, output and tool admission before asynchronous cleanup. A null
operation ID targets this connection's pending Start or current operation, so
cancellation works before Start returns an ID. Late callbacks cannot revive an
ended operation. Repeated End is harmless; a stale identity cannot cancel another
operation. A new Start must not overlap unfinished provider cleanup.

PTT is admitted only in a ready operation. Utterance and output identities must
not be reused within an operation. No input is sent before press acknowledgement;
release submits at most one nonempty turn. Abort, device loss and finite held-PTT
timeout discard uncommitted input. No continuous capture or pre-roll is required.

Only the configured native source may own the cloud operation. Legacy cloud
ingress and native ingress are mutually exclusive, selected at Rio startup.
Independent Windows local fast-lane actions remain available.

Status communicates current readiness and activity, not inferred success from a
previous reply. A status without an operation cannot claim active input/output.
The gateway and desktop must establish initial status delivery, update triggers
and the distinction between provider generation and audible playback as part of
their implementation, then record that shared behavior here.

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

Rio maps output identities to provider items. `output_done` means generation and
transmission have finished; it does not mean audio has been heard. Rust reports
conservative rendered positions in the wire sample timebase, with complete only
after playback drains. Queued samples must not be reported as heard. The device
implementation owns resampling, buffering measurement and progress reporting.

The desktop device component enumerates selected CPAL device IDs and usable
formats without opening an input stream at Ready. Only a successful utterance
admission starts its input stream. The audio callback transfers at most 8,192
raw samples per chunk through a preallocated 16-packet SPSC ring. A worker mixes
channels, resamples to the profile's 24 kHz PCM16 mono and emits full frames plus
one final tail. Release stops the input stream, joins and drains the worker,
then returns the exact contiguous sample count. Callback loss, conversion failure
or the profile input cap aborts the utterance without a successful partial count.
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

The device component checks progress and current CoreAudio accounting every
50 ms while output is active, and exposes the latest measured result to its
caller. A two-second interval without measurable progress, unknown or
changed accounting, clock regression, device error, sequence failure or overflow
revokes readiness and stops/flushes the affected output. Interruption fences
callbacks, drops the stream and returns the last conservative cursor before
later data can resume it. Retired IDs stay suppressed within the operation; at
256 retired IDs, a fresh operation is required. These are software timing bounds,
not acoustic device qualification. The native-client transport will consume
these results and own wire reporting when it is integrated.

Press during output and End stop local playback promptly. Rio retires old response
authority before successor input or further tool dispatch, and reconciles provider
history using the played position. Stale frames and completions cannot revive old
speech. If playback position or reconciliation is unreliable, end the operation
and require fresh Start. Device change revokes readiness until re-established.

The media client and provider adapter must implement bounded buffering and test
realistic output bursts, blocked playback and interruption through their actual
paths. This document does not select a credit-window algorithm or driver-buffer
formula before those implementations exist. Transcript text is bounded display
content, not execution evidence or durable history.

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
included in snapshots. Publish `executed` or `rejected` on an observed Core result,
or `unknown` when timeout, connection loss or lost correlation prevents observing
the result. End alone does not settle a dispatched action; its reservation remains
until the existing correlation path settles it. A snapshot with no settled records
returns `not_retained`, which does not assert that no action is still in flight.
Records preserve operation, trace and validated intent identity. Already-dispatched
Core actions can finish after End; End cannot undo them. Only results within the
existing Core correlation window update their outcomes. There is no persistence,
cross-restart recovery or automatic action replay.

Snapshots contain only records for the requested operation, with unique trace IDs.
`retained` has at least one record; `not_retained` has none and covers empty,
expired, unknown operations and restart. Keep executed, rejected and unknown
results distinct. The session implementation chooses finite retention/capacity;
the gateway must serialize snapshots within the wire limits. Reasons are bounded
sanitized codes or summaries, never raw payloads or credentials.

## Payload examples and sequence

These are schema-valid v1 examples, not captured runtime traffic. Each object is
one UTF-8 line followed by LF on the socket; formatting below is for readability.
The schema remains authoritative. This abbreviated sequence assumes valid local
socket permissions and omits heartbeats and status notifications.

### Connect

Client sends hello; Rio accepts the version with the matching request ID.

```json
{"type":"hello","request_id":1,"version":1}
```

```json
{"type":"reply","request_id":1,"result":"ok","operation_id":null,"reason":"version_accepted"}
```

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

`npm --prefix rio run validate:contracts` compiles the directional schema with its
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

Run `npm --prefix rio test -- src/transport/native-client.test.ts` and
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

Shared fixtures establish message compatibility between consumers. Integration
qualification exercises those consumers together; it must not substitute a
second implementation of their state machine. Runtime-dependent wire changes
must update this guide, schema and affected consumers together.
