# Local native client protocol

## Scope and authority

The Rust client owns capture, device selection and playback. Rio owns the
conversation and provider session. [Voice v4](rio-voice-v4.md) defines the
WebSocket handshake, control messages, binary PCM and recovery rules.
[Native behavior](../specs/native-client-voice-session.md) owns the user-visible
requirements. The [Rio boundary](../arch/rio-boundary.md) describes provider
and Core authority.

## Local connection and trust

On Windows and macOS, leave `KIKI_RIO_CLIENT_ENDPOINT` unset for managed
discovery. Startup and **Connect / Recover** leave any existing
`rio-endpoint.txt` untouched. The desktop client neither restores a target
from this file nor creates it. **Connect / Recover** accepts `managed://local-rio`
and the exact default local socket path as names for this same target. The client checks
the same-account service through [local management](rio-local-lifecycle.md)
and attaches only to the verified voice endpoint. The macOS Unix management
socket carries no voice. If the service is absent, explicitly choose
**Run General Rio** to launch an app-owned service, or select another Rio Host.

For standalone macOS loopback or a paired host, follow the
[remote guide](remote-client.md#run-v4-on-one-mac). A `tcp://` address
cannot select a Voice v4 route. The client rejects it before replacing
the current worker.

## WebView voice effects

The main WebView on Windows, macOS and iOS invokes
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

Connect waits for the current worker to retire before replacing it. Explicit
End stops local media and requests operation closure. Detachment releases
local devices; a new connection reads authoritative state before any further
press. See [voice handoff](rio-voice-v4.md#voice-handoff) for media selection.

## Paired Rio settings

The main client WebView invokes
`client_command_confirmation_default({ epoch, operation })` from Conversation
settings. Use the current attachment epoch from `connection_id`. The
`availability` action returns whether the active paired stream negotiated the
feature and finished conversation recovery. The `get` action returns the current boolean. The `set` action takes
a boolean `value` and returns the applied value on confirmation. A stale
attachment cannot change the setting. The WebView reads the current value when
the settings screen opens and offers a fresh read after an unconfirmed write.

See the [protected conversation protocol](rio-voice-v4.md#command-confirmation-default)
for the feature and authorization rules.

## Shared Rio activities

The Frontend observes the negotiated activity selection in its native client
snapshot. `client_activity` sends a List, Start, or End request on the
authenticated attachment using the displayed conversation and selection
revision. A paired observer uses this command while the current voice owner
keeps microphone input, PTT, and playback. **DCS 활동 종료** returns the shared
conversation to General without stopping the simulator or Integration.

See [shared activity selection](rio-voice-v4.md#shared-activity-selection)
for recovery and revision rules.

## Conversation mode reporting

The [native transport decision](../adr/native-client-transport.md) requires
Voice v4 on every route. The [handshake](rio-voice-v4.md#connection-sequence)
establishes the initial mode. On a shared connection, follow the negotiated
[activity selection](rio-voice-v4.md#shared-activity-selection).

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

The [Training behavior spec](../specs/radio-training.md) owns drill and timing
requirements. Current Go Rio uses the [v4 protocol](rio-voice-v4.md).

## Capture, playback and interruption

A press opens local capture while the worker requests admission. The worker
buffers samples until Rio grants the utterance. Denial discards them. A
release before the grant records the tail and final count so that a later
grant can send the complete utterance once. See the
[PCM and session rules](rio-voice-v4.md#pcm-and-session-state) for ordering,
interruption and playback reports.

The desktop device component enumerates selected CPAL device IDs and usable
formats without opening an input stream at Ready. The audio callback transfers at most 8,192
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

On Windows, the CPAL callback clock must advance. A smaller WASAPI buffer
can move the estimated playback start earlier than the previous estimate.
The desktop client schedules each buffer no earlier than the estimated end
of its predecessor, even when that buffer is entirely silent. The cursor
advances in submission order only after the callback clock has passed the
estimated end of the valid audio in each buffer. Silence contributes no samples.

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
speech. Report an unavailable position explicitly when the device cannot
measure it. The [provider and client lifecycle](rio-voice-v4.md#provider-and-client-migration-requirements)
defines history correction and recovery. Device change revokes readiness
until re-established.
The provider adapter must test realistic output bursts, blocked playback and
interruption through its actual path. The desktop device tests cover bounded
capture, output queues and conservative measured progress without claiming
physical playback qualification.

## Transcript and device display

Transcript text is bounded display content, not execution evidence or durable
history. The schema permits an optional Training display role on Rio speech.
The Training adapter supplies Tower attribution for Role Voice Provider output
and Instructor attribution for Flight Instructor output, including forwarded
provider transcripts. Pilot events omit it. Session admission and the desktop
require Training mode for a present role; invalid role data follows the existing
invalid-event path before projection. An absent role remains valid and displays
the generic speaker. Display attribution never grants turn or audio authority.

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

## Verification

The [Rust worker tests](../../crates/kiki-desktop/src/client_transport/voice_v4/tests.rs)
exercise explicit loopback, managed recovery, supervised socket ownership,
protected reconnect, bounded upload and playback interruption. The
[endpoint tests](../../crates/kiki-desktop/src/client_endpoint.rs) check address
selection and rejection. The [remote guide](remote-client.md#verification-and-qualification)
separates software evidence from physical device qualification.
