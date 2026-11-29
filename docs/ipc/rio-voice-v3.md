# Kiki Rio voice v3

[Schema](../../contracts/rio-voice-v3.schema.json) ·
[Wire profile](../../contracts/rio-voice-v3.json) ·
[Shared test vectors](../../contracts/fixtures/rio-voice-v3.json)

This contract governs both clients as they migrate. The standalone service
accepts General Conversation and explicitly configured OpenAI DCS on loopback.
The provider setup and verification scope are documented for
[Grok Realtime Voice](../../kiki-rio/README.md#grok-realtime-voice) and the
[OpenAI personal route](../../kiki-rio/README.md#openai-personal-route).
See the [configured DCS route](../../kiki-rio/README.md#configured-dcs-route)
for its offline verification scope.

Validate NDJSON messages by direction. Apply the profile limits to the encoded
line including its newline, to decoded PCM frames, and to the complete
utterance. Count decoded UTF-8 bytes for each prompt field.

Use version 3 in the opening `hello`. Clients translate a local PTT press into
`utterance_start`. Rio rejects unsupported versions and message types.

On reconnect, Rio sends a first authoritative status for the new connection.
For an open operation, that status reports the next available utterance ID.
Delivery of a Start or End reply sent on the previous connection is not
guaranteed.

Both clients keep one pending utterance. Capture begins on PTT press within an open
conversation. Admission releases contiguous samples from offset zero exactly once, even
after PTT release.

At each PTT press, snapshot the control, transmit slot, tuned frequency in MHz and
addressed recipient (name, type and category). While admission is pending, append the
next capture to the same utterance ID only if those values all match. A retune on the
same slot is busy. For Frontend input without channel context, compare only the PTT
control.

The combined utterance accepts up to 480,000 captured samples inclusive. At the first
excess sample, discard the entire pending capture. If admission subsequently succeeds,
send one `input_abort` for that lease and submit no audio or end frame. For an admitted
capture within the limit, send one `utterance_end` with the total captured sample
count.

If admission arrives during the second press, flush the buffered samples and continue
live at the next offset until release. A different PTT, channel or recipient is busy
while the first request is pending. Discard a delayed fallback without appending or
queuing it.

The playback guard remains active after `output_done` until the client reports
`playback.complete` or retires the output. Integration discards a fallback rejected
as `busy` and never retries it on playback completion.

Windows Integration reports normal `playback.complete` once after CPAL's estimated
playback time for the end of the last valid device frame has passed. It adds the
frame's offset at the device sample rate to the buffer's first-frame playback
estimate and checks the result on the same stream clock. The same output owner
and route must carry all original PCM to the callback, including the resampler
tail. Padding does not increase the original sample count or extend the valid
device frames. An observed output error, loss, interruption, owner or route
replacement, or unavailable timing invalidates a pending completion. The client
resolves completion while the matching owner and route are current. A later
route change does not revoke that result, and the existing operation and
connection checks still govern its delivery. This is an estimate of playback on
the selected device. The interrupted-playback position rules still apply.

A press after the client has sent `utterance_end` starts a new utterance with a fresh
ID. End, rejection and connection loss discard the pending audio. End invalidates a
late approval immediately.

Either client may include optional channel or recipient context in
`utterance_start`. Context applies to that utterance alone. Discard it when
the input is aborted. Integration labels buffered fallback with its recipient
class. When direct input or a provider reply is active, Rio rejects the
fallback without interrupting either one.

## Configured DCS turns

Rio keeps the admitted routing context with the input and its corresponding
provider response. The configured DCS route uses authenticated state and
control endpoints described in [Core–Rio IPC](core-rio.md). Rio installs the
verified Core context before committing input to the provider. If Core state
is unavailable, the voice turn can proceed without DCS authority. An observed
mission or generation change ends the operation and resets provider history.
A seat change retires obsolete work and preserves discussion for the mission.

The standalone TCP client can provide channel and recipient hints for
read-only turns. Execution requires independently verified client authority.
Rio withholds those hints from action-capable provider turns. A recipient
the pilot explicitly names becomes the requested recipient. For a request
relative to the current radio, Core uses its own active-radio and recipient
state when deciding admission.

Core supplies qualified observations and validates action requests. Rio
correlates each sent request to its Core trace and originating operation.
After End, request `outcomes` for the original operation ID to inspect a
retained result.

A lost response after dispatch yields an unknown result. A queued result
confirms admission to the owner's queue. The Go service keeps up to 128
in-flight and settled records in memory and expires settled records after
60 seconds. General and Training have no Core action route. Integration
continues to own local recognition and cockpit fast-path handling.

## Provider and client migration requirements

In either app, the user selects Start to open a conversation and End to close
it. Start carries the initiating app’s optional prompts once. If the client
sends End before receiving the new operation ID, it uses `operation_id: null`.
Rio closes the operation, or succeeds if already idle. An explicit stale ID
leaves the current operation open. Releasing PTT ends the utterance. Closing
the app detaches the client.

On reconnect, use Rio's current operation and next utterance ID. Integration
reapplies a pending explicit End once when its target was already known or
was established by reading the matching successful Start reply on the old
connection, and the first authoritative status names that same operation.
An idle status needs no further End, including when Rio already processed it.
If the target is unknown or the status names a different operation, show the
current state and allow a new explicit End. Never send a recovery End with a
null target. In idle, wait for explicit Start. Do not replay prompts, audio,
or other commands during recovery.

An interruption describes the previous output. Use `none` when there was no
output to interrupt. For `position_estimated`, count response samples handed
to device playback, excluding queued samples. Rio asks the provider to retain
the heard prefix. For `position_unavailable`, remove just the interrupted
assistant item. Earlier exchanges remain in the provider conversation.

Block old audio before admitting the waiting utterance. Recover the local
audio path first if old output could still play. Start one history-correction
deadline once the old output has stopped and late frames can no longer play.
Duplicate interruption reports keep the original deadline. A matching
acknowledgment releases the waiting utterance once.
If the deadline expires and the provider session is still usable, continue in
that session and mark the correction unconfirmed. A late acknowledgment only
updates its original output. Require a fresh Start only after unrecoverable
provider session loss. Qualify these paths against both live providers during
migration.

## Using the vectors

Each scenario starts independently from its stated operation and media state. For each
step, deliver the input and compare the listed observations in order. Client and server
entries are wire messages. Local actions, PCM capture, transport changes, Rio lifecycle
completion, provider acknowledgments and clock events drive the harness. Effects are
local observations. Compare messages on the channel under test, excluding incidental
heartbeats and unsolicited status updates. An empty expectation means no relevant wire
message or effect.

On reconnect, transport events refer to the new attachment after the old one closes.
Run common cases against both clients and run producer-specific fallback cases against
Integration and the Rio admission handler.

For a `client_pcm` expectation, compare the operation, utterance, contiguous start
offsets and concatenated decoded PCM bytes. Producers can choose any legal frame split.
Compare `utterance_end.final_samples` with the total across steps. A `runs` array
encodes signed 16-bit little-endian sample values and repeat counts in order;
`capture_runs` uses the same encoding for large input segments.

After a discard, a late grant only releases the lease. The drain scenario observes both
the busy reply and the absence of any later fallback retry.

The contract validator checks direction, format and expected schema validity. The
scenario expectations also specify behavior for future Go and Rust peer tests.
