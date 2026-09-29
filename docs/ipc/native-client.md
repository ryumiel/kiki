# Local native client protocol

## Scope and authority

This is the intended v1 protocol for one Kiki Rust/Tauri client and Rio on the
same Mac. Runtime support is not implemented. Core can be a separately launched
local simulation; later remote Core uses the existing Core–Rio boundary. Rio
remains a Node/TypeScript service.

[Message schema](../../contracts/native-client.schema.json) owns JSON shapes;
[profile](../../contracts/native-client-v1.json) owns framing/audio parameters and
numerical resource limits. Validate against the schema's `client` or `server`
definition for the receiving direction. [Behavior](../specs/native-client-voice-session.md)
owns pilot-visible semantics, and [Rio architecture](../../rio/architecture.md)
owns provider/tool dispatch. Neither the existing audio ingress nor Core contracts
change shape.

## Local connection and trust

Use one Unix-domain stream socket at the profile's relative path under the
resolved Kiki data directory. In native-client mode, both peers must use the same
absolute data root. At native-client path resolution, reject a nonempty relative
`KIKI_DATA_DIR` override with `data_dir_not_absolute` and guidance to configure the
same absolute value for both processes. Do not expand it against a process working
directory. For this mode, trim surrounding whitespace consistently before testing
or using the override; do not perform shell or home-directory expansion. If the
override is absent or empty, use the existing default resolver but require its
result to be absolute; when launch modes select different defaults, configure an
explicit shared absolute override. These are requirements for the future native
client and gateway, not claims about today's general-purpose path resolvers.
Before creating or connecting, both peers measure
that absolute socket path in UTF-8 bytes, reject embedded NUL, and enforce the
profile's `max_socket_path_bytes` limit. The limit reserves a terminator in
[Darwin's 104-byte socket path](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/sys/un.h).
On overflow, report `socket_path_too_long` locally with guidance to select a
shorter absolute `KIKI_DATA_DIR` for both processes and restart. Do not truncate,
hash, silently relocate or fall back to a network endpoint. A shorter path must
still satisfy the same ownership and permission checks.

Both peers validate every existing directory component from the filesystem root
to the socket parent before use. Reject symlinks, owners other than root or the
current user, group/other write permission (including sticky shared directories),
and ACLs granting another non-root user write, delete or child-replacement rights.
Do not resolve away symlinks before checking them. This deliberately excludes
shared temporary directories and data roots another user can rename. Reject an
unsafe chain with local `unsafe_socket_path` guidance to choose a private data
root; do not repair another owner's directories. Missing directories may be
created only beneath an already validated parent and must be checked afterward.
Rio creates the private socket parent with mode 0700 and socket mode 0600, both
owned by the current user; peers reject broader permissions or other ownership.
An existing endpoint must be a socket, never a symlink or another file type.
These checks protect the whole pathname against replacement by other local users.
Root and malicious processes running as the same user are outside this isolation
boundary. Private path permissions are the authentication mechanism; no additional
peer-credential or token protocol is required for this v1 boundary.

Rio must acquire a nonblocking exclusive OS advisory lock on `service.lock` in the
verified private socket directory before inspecting, removing or binding the
socket pathname. The lock file is a regular, nonsymlink, current-user-owned file
with mode 0600. Keep its inode stable: never unlink or replace the lock file, and
hold the lock descriptor for the service lifetime, including socket shutdown and
cleanup. Lock contention is an already-running-service error. Process termination
releases the OS lock, so there is no PID-file expiry or stale-lock stealing.

Only the lock holder may test an existing socket and remove it after connection
refusal, then bind while still holding the lock. A successful connection means
already running; other errors fail closed. On shutdown, close the listener and
remove only the socket entry this instance bound before releasing the lock. A
client never removes a socket. A refusal observed before acquiring the lock never
authorizes cleanup. This serializes concurrent starts and prevents a second Rio
from unlinking a socket that the first has just bound.

This protects against other local users and browser network access. It does not
attempt isolation from a malicious process with the same user privileges. There
is no pairing server, reusable client token, media ticket, TLS listener, discovery,
LAN client endpoint or browser client in v1. The OS-authenticated connection owns
both input and output. Reject a second connection with busy and close it. A
same-user replacement can query retained outcomes after the old socket closes;
it acquires no old voice authority.

## Framing and bounded delivery

Send UTF-8 JSON followed by LF, one schema-valid object per line. LF is excluded
from the profile's byte cap. Reject a line exceeding the cap before buffering it
fully; malformed JSON, unknown fields/types or a wrong-direction message close
the connection and operation. An exact version-1 hello is required before other
messages; a missing/invalid hello reaches the handshake deadline and closes.

Audio is base64 PCM16 little-endian mono. A frame contains 1 through the profile's
maximum samples; reject invalid base64, odd decoded length or oversize payload.
The schema's `kiki-pcm-base64` format requires canonical standard padded base64:
decode with the language's codec, then re-encode and require exact string equality.
The decoded bytes must be nonempty, even in length and within the profile's frame
limit. This rejects whitespace, URL-safe aliases, missing padding and nonzero
padding bits even when a decoder tolerates them. Do not duplicate the codec with
a handwritten regular expression.
Using JSON avoids a second binary codec for this small local stream. The transport
is ordered: accept only the next contiguous `start_sample`. A duplicate or gap
aborts input or output, with no reordering/retransmission buffer. Partial final
frames are permitted. Position counts are exclusive sample counts from zero.

Use one writer with separate bounded unsent control and media queues. Prioritize
End, input abort, output abort and heartbeats; release and output_done are barriers
that cannot overtake their preceding audio. A blocked write reaches its deadline
and closes the connection. Media overflow aborts the affected utterance/output;
control overflow closes the connection. Retire unsent old audio immediately on
abort/End. The receiver keeps an equivalent bounded media queue; control handling
must not wait for audio playback or provider completion.

Both peers emit heartbeats even when idle. Any valid incoming message renews the
peer timer; timeout closes the connection. No application reconnection/replay is
hidden in the transport. Automatic socket reconnection may restore a visible idle
attachment, but only a new explicit Start creates voice authority.

## Commands and operation ownership

Commands use consecutive request IDs beginning at one per connection. Advance by
exactly one for each new command, including commands returning busy or invalid.
A skipped ID is a protocol error that closes the attachment; never admit a Start
that jumps to the schema's integer ceiling.
Allow one outstanding command, except End/input_abort may preempt it. Rio replies
once with the matching ID; outcomes returns its snapshot instead of a generic
reply. A duplicate/lower ID returns stale without repeating a side effect. There
is no retry cache: on reply timeout close the attachment, stop media and require a
new operation. The special Start deadline includes provider connection/configuration.
The profile's command-count cap covers ordinary commands, including hello.
Reserve cap + 1 exclusively for a final End; this terminal slot is outside that
count and must fit every command/reply request-ID bound in the schema. At the cap,
the client stops other commands and sends End with the next ID, even if Start is
still pending. Rio acknowledges End, then retires the attachment; reconnect at
idle before issuing further commands. Invalid use of the terminal slot closes
the attachment. Replies to a preempted command cannot restore state.

Hello succeeds before `media_ready`. Ready asserts that Rust has permission and
usable devices; it starts no capture. Start allocates a random 128-bit operation
ID and opens/configures the provider; return success only after acknowledgement.
A repeated Start while active returns the existing ID. Failed/timed-out Start
cleans up the attempted provider and returns unavailable through status/not_ready.
End revokes operation authority before asynchronous cleanup and replies promptly;
provider closure has its own bound. End with null operation ID closes this connection’s pending Start or current
operation, including before Start returns its ID. A delayed Start callback must
not revive a canceled operation. A repeated End for the just-ended operation
succeeds without changing anything. Other noncurrent operation commands are stale.
No new Start succeeds until old provider cleanup completes.

Each admitted PTT uses an increasing utterance ID; the utterance itself is the
input lease, with no separate lease object. Press is rejected until media/provider
ready. Duplicate press is stale or busy, never a second turn. Release's sample
count must equal the contiguous received input count because its line follows all
input audio. Before forwarding every frame, require received_samples +
decoded_frame_samples <= max_utterance_samples from the profile. Exceeding it
aborts the utterance with input_aborted reason capacity, even if frames arrive
faster than real time. Empty release stays idle. Mismatch, explicit abort, held-PTT timeout
or overflow discards the utterance; fresh PTT is required. No continuous capture
or pre-roll is required in v1. No input is sent before press acknowledgement.

Only the statically configured native cloud source may use this operation. In
native-client mode, legacy cloud ingress is rejected; in legacy mode this endpoint
is disabled. Changing cloud source requires Rio restart and prior operation
closure. Independent Windows local fast-lane actions remain available.

## Output and interruption

Rio assigns increasing output IDs within the operation and maps each to its
provider response/item/content identity. Output IDs never repeat. Only one output may remain uncompleted by the client.
Hold later provider audio items within the provider-output queue bound until that
output completes; overflow aborts the operation rather than growing a backlog. At the output
cap end the operation and require fresh Start. `output_done` means generation
and transmission complete, not playback complete. Transcript text is the last at most 4096 characters of a cumulative
display value per speaker; it is not an execution result or durable history.

Provider audio can arrive faster than real-time playback. Rio buffers at most the
profile’s provider_output_queue_samples across active and waiting items. It sends
only when the candidate frame’s end_sample minus the client’s acknowledged
played_samples is no greater than media_queue_samples; this uses the existing playback cursor, not a second credit
protocol. Rust reports progress at the profile interval while output is active.
Validate every playback report against the current output ID and monotonic
0..sent_samples cursor before granting this window; stale output reports cannot
advance another output. Invalid current cursors close the operation.
Output overflow still aborts explicitly; qualification must test realistic provider
bursts and adjust the owned bounds if necessary.

Rust reports the highest contiguous sample position conservatively rendered by
the device. Compute it in the fixed wire sample timebase: floor the consumed
position after sample-rate conversion and subtract a conservative upper bound on
remaining device/driver buffering. Clamp monotonically to received samples. If
that upper bound cannot be established, abort output with zero played position
and set media_ready false instead of claiming queued samples were heard.
Media readiness requires device_buffer_bound_samples + max_frame_samples <=
media_queue_samples in the fixed wire timebase. Reserve a full frame of headroom
to avoid a stalled send window; test equality and one sample over the bound. Otherwise report unsupported device
timing instead of admitting a stream that cannot advance. The implementation
must expose its measurement assumptions for device tests.

On press during output, Rust stops and flushes local playback first. From local press or End onward, Rust suppresses all arriving output until an
accepted press reply forms an ordering fence. Rio retires the active response
even if the client has not seen an output ID, purges its old unsent media, and
sends the reply before any successor output. A rejected press keeps the sink
suppressed until a later accepted press in a ready operation. The press
carries the interrupted output ID and its final played position (null/zero if no
output). Rio verifies any non-null ID is the last uncompleted output and the cursor
is monotonic and no greater than sent samples. Unknown IDs or contradictory
cursors close the operation; null means no observed output and conservatively
zero played samples. Rio retires the response before admitting successor input
and reconciles provider history. If reconciliation is unreliable, close the operation
and reject this press as not_ready; explicit fresh Start is required. Abort events
and stale frames cannot revive old output. Client-detected output gaps, blockage
or device change send aborted playback and media_ready false; readiness must be
renewed. After the last sample is consumed, wait out the established device-buffer upper
bound on a monotonic clock before reporting the final position and complete.
While buffered output exists, no rendered progress within the profile timeout
aborts output and revokes device readiness; it cannot remain active indefinitely.

media_ready false aborts uncommitted input and revokes further PTT admission;
if output is active Rust stops it and reports aborted with the final cursor.
For server-initiated output_abort Rust also stops/flushes and reports aborted.
Rio waits at most the write deadline for that final cursor, then closes the
operation if reliable reconciliation is unavailable. Device changes cannot
silently retain old capture or playback readiness.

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

Keep at most the profile's number of records in memory, keyed by Core trace and
operation. Each record retains the validated request's `intent_id` alongside its
trace ID before dispatch; it is immutable through completion and snapshot replay.
This identifies which action the pilot observed even after reattachment, without
exposing tool arguments or requiring access to Rio's provider/Core request.
Reserve a slot before dispatch, including pending and unknown records;
if all slots are occupied by unexpired records, reject new dispatch as capacity.
Expiry starts at terminal result; pending records reach the existing Core timeout
and become unknown. Expire terminal records after the retention interval; no
persistence, cross-restart recovery or automatic replay exists.

Only results observed inside the coordinator correlation window update records.
End affects provider delivery, not a pending action's observation. The client can
request a bounded snapshot for its operation after End or same-user reattachment.
`retained` means at least one current record exists; `not_retained` deliberately
covers empty, expired, unknown operation and process restart. Individual executed,
rejected and unknown states remain distinct. `reason`, trace IDs and intent IDs use the required `kiki-safe-text` format
and schema length caps. At 128 records the compact JSON snapshot remains below the
line cap (verify worst-case serialization); do not add unbounded fields. Reasons
are short codes or sanitized summaries, never raw payloads or credentials.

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

`npm --prefix rio run validate:contracts` compiles the native-client schema with
its required formats, exercises the committed positive/negative fixtures and
checks profile/schema bounds and maximum snapshot serialization. These are
contract checks; runtime transport and lifecycle conformance remain unimplemented.

Validate positive and negative message fixtures against each directional schema,
including byte/base64 and stateful conditions not expressible in JSON Schema.
Exercise partial lines, queue saturation, mismatched sample counts, stale IDs,
second connection, wrong owner/permissions, half-open peers and command preemption.
Include two concurrent Rio starts against a stale socket, lock release on process
exit, and shutdown/start overlap: exactly one instance may bind. Reject a socket
beneath a writable or symlinked ancestor, including ACL-granted replacement access.
Verify that a relative override is rejected from different working directories
and that the same absolute override derives the same endpoint in both peers.
Check consecutive command IDs, a skipped maximum-valued Start, Start at the
ordinary command cap followed by terminal End, and reconnect resetting IDs to one.
Instrument final Core dispatch independently from provider delivery. Prove that
End just before dispatch prevents it and End just after dispatch retains observed
results without speech restart. Real device tests must distinguish queued audio,
software stop and the final audible sample. None of these tests is implemented by
adding this contract.
