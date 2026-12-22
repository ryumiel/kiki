# Rio Voice v4

**Candidate.** [Voice v3](rio-voice-v3.md) remains live until the
[coordinated switch](https://github.com/ryumiel/kiki/issues/1429). Replace
both peers together. There is no runtime version selector, fallback decoder,
parallel listener or second audio connection. Pairing, local management,
Core playback and provider protocols retain their own versions and encodings.

Use the [profile](../../contracts/rio-voice-v4.json) for wire constants and
the [vectors](../../contracts/fixtures/rio-voice-v4.json) for examples.
Validate text against `definitions/client` or `definitions/server` in the
[non-shared schema](../../contracts/rio-voice-v4.schema.json) or the
[shared schema](../../contracts/rio-shared-conversation-voice-v4.schema.json).
Resolve relative schema references against their `$id` from the local
registry, including the unchanged v3 and conversation/1 definitions. Register
the [Voice formats](../../scripts/contracts/native-client-formats.cjs)
and enforce the prompt limit on decoded UTF-8. Reused schemas confer no
permission to send NDJSON, JSON audio or an earlier hello.

## Connection sequence

1. Select the existing route. Use a numeric IPv4 or bracketed IPv6 address
   and a decimal port from 1 through 65535. Explicit cleartext loopback uses
   `ws://127.0.0.1:<port>/voice` or `ws://[::1]:<port>/voice`, for example.
   A protected target such as `wss://192.0.2.1:<port>/voice` identifies the
   pinned pairing route below, including its pre-upgrade exchange. Reject
   unspecified and multicast addresses, user info, other paths, query strings,
   fragments and redirects. Never infer permission from the URL.
2. Complete the applicable admission steps below. Reuse that exact socket,
   including any bytes buffered across protocol boundaries.
3. On it, send RFC 6455 HTTP/1.1 `GET /voice` with the selected authority
   as `Host`, version 13 and a fresh WebSocket key. Verify the `101` response
   and accept key. Use native clients only: reject browser `Origin` requests,
   extensions and subprotocols. No compression. Mask client frames. Fail
   closed on a failed upgrade. Keep the existing bounded admission deadline.
4. Send one text `hello` first. Rio checks the route, version and admission
   before accepting, then sends a correlated `hello_reply` and authoritative
   `status`. No operation or provider setup starts on connection. Only an
   explicit Start can open an idle operation.

| Route | Before upgrade and at admission |
| --- | --- |
| Managed (`managed://local-rio`) | Verify the same-account management peer, live process and fresh Ready status under [local lifecycle](rio-local-lifecycle.md#transport-and-authority). Connect to its verified bound endpoint. Unpaired deterministic loopback uses non-shared Voice. For a protected profile also complete protected entry. Serialize successful hello admission with Stop. If Stop wins, close without success or attachment. |
| Supervised (including `owned://general-rio`) | Verify the exact live child and reverse launcher socket tuple on private loopback. Retain the lifetime pipe, retirement fence and one-writer rule through admission. Use the verified shared attachment for [Frontend](rio-voice-v3.md#supervised-frontend-admission) or [Integration](rio-voice-v3.md#verified-supervised-core-relay). Its connection-local identity grants no durable pairing. |
| Explicit loopback | Use only an enabled unpaired listener and a loopback address. Use non-shared Voice. Keep manual Core authorization separate after hello on eligible DCS attachments. |
| Protected, including managed protected | Follow [protected entry](rio-voice-v3.md#protected-entry) through enrollment on its separate connection if needed, then a full pinned TLS 1.3 reconnect, pairing ALPN selection and successful installation check. Upgrade **inside that same TLS stream** after the reconnect reply. The `+conversation/1` variant selects shared messages. Plain pairing selects non-shared messages, subject to existing profile restrictions. Recheck enrollment, revocation and LAN policy. |

For example, a shared peer can exchange these two separate text messages:

```json
{"type":"hello","request_id":6,"version":4,"optional_features":["voice-handoff/1"]}
```

```json
{"type":"hello_reply","request_id":6,"version":4,"result":"ok","mode":"general","reason":"version_accepted","optional_features":["voice-handoff/1"]}
```

Offer optional features only on shared connections. Use only the intersection;
an absent list is empty. Preserve [shared recovery and restart](rio-voice-v3.md#protected-shared-conversation)
ordering: status, snapshot, retained history through its cutoff, ready, then
live events in publication order. Apply independent feature and grant checks.
Keep `upgrade_required` for incompatible Core profiles and
`protected_shared_required` for realtime General on a non-shared route.
Neither admits the peer.

### Rejection

Raw NDJSON at the upgrade boundary fails HTTP framing on either route.
Close the transport without a Voice reply or WebSocket Close. Never parse
its request ID. TLS failure, upgrade failure and EOF convey no Voice version.

After upgrade, an otherwise valid shared hello declaring another positive
31-bit version gets `{"type":"hello_reply","request_id":4,"version":4,"result":"invalid","reason":"unsupported_version"}`
for request 4. Echo the actual request ID and send Close 1002 immediately
after the reply. On a non-shared version mismatch send only Close 1002.
A malformed opening message, including an ambiguous or invalid ID, gets
only Close 1002 on either route. Send no status and admit no operation.
Clients require a matching ID and version 4 success before proceeding.

## Message and history limits

Process complete WebSocket messages in order per direction, including across
fragmentation. Bound reassembly. One text message contains one UTF-8 JSON
object with unique keys. One binary message contains one PCM chunk. Reject
arrays, concatenated objects and Base64 audio controls. Use Close 1007 for
invalid UTF-8 and 1009 for excessive message size. Use 1002 for malformed
wire data; preserve defined application rejections for valid requests.

Count the actual encoded text payload, including escapes and whitespace,
before parsing. Exclude WebSocket headers, masks and control frames. Append
no line ending and reserve no byte for one. For example, encode the vector
transcript containing `한` (three UTF-8 bytes), padding with spaces just
before the final brace to 65,536 bytes. One more space fails.

Retain the encoded `conversation_history` objects. Sum those payload lengths
alone. Evict oldest first until both count and byte limits hold, preserving
sequence numbers, the snapshot cutoff and `history_truncated` semantics.
For example, 4,096 records of 2,048 bytes exactly fill 8,388,608 bytes.
Adding one byte to the last record evicts the first. An in-progress recovery
keeps its captured window. History never initiates playback or dispatch.

## PCM and session state

The profile gives zero-based byte offsets. Read kind at byte zero (`01`
hex for client input, `02` for Rio output). Decode exactly 32 lowercase hex
digits left to right into 16 operation bytes, preserving leading zeros.
No UUID field reordering. Follow with the utterance ID for input or output
ID for output, then the zero-based start sample. Both integers occupy four
little-endian bytes. IDs are positive and offsets nonnegative; each fits
31 bits. After the 25-byte header, read 1–480 signed little-endian 16-bit
mono samples at 24 kHz. Reject unknown kinds, truncated headers, empty,
odd or oversized payloads. Message size is 27–985 bytes inclusive, odd.

For example, the first input vector ends in `0080ffff3412` (−32768, −1,
4660). Concatenate `hex` and `append_zero_samples` copies of `0000`
(default zero); append that many zeros to the expected sample array too.
The `session` vectors assume the first `utterance_start` has been granted
and `next` samples accepted. A codec can validate individual fields. The
session must check direction, selected attachment, live operation and lease,
current output, contiguous offsets from zero, and terminal counts. Compute
the exclusive end without wrap; bound it by 480,000 for input and the
31-bit final count for output. Reject gaps, duplicates and stale deliveries
without advancing state or replaying media.

Preserve [capture and PTT admission](rio-voice-v3.md#voice-stream). Release
buffered audio once on grant. Overflow discards the pending utterance and
causes one `input_abort` on late grant. Otherwise `utterance_end` reports
the exact total. `output_done` reports samples sent. Only matching playback
through that count earns completion. Stop old playback before requesting
interruption, fence queued output and report the estimated heard prefix or
`position_unavailable`. Preserve [history correction and End recovery](rio-voice-v3.md#provider-and-client-migration-requirements).
On reconnect repeat admission and use fresh status and next utterance ID.
Never replay pending input.

Choose the response route once. Voice Only receives binary output.
For [Character](rio-voice-v3.md#character-audio-and-video), the owner gets
`character_audio` ranges and still reports playback over Voice. The
[independent Character sender change](https://github.com/ryumiel/kiki/issues/1430)
uses this same output chunk on `character-av/3` WSS. Existing publisher
versions and WebRTC delivery stay intact until their own transition.

## Mission timer exchange

Negotiate `rio-mission-timers/1` mutually with records and World Model
support on the verified shared relay. Otherwise omit and reject timer
tools and ignore legacy offers. Send start or cancel via `core_relay_invoke`
with the current notice scope. Match `core_relay_result` to the original
attachment, conversation, publication, provider and call. An executed
`{"timer_authorized":true}` output permits one change after revalidation.
Deliver the outcome in conversation order and reminders through the usual
output stream. Integration sends no reminder notice. See
[Core–Rio IPC](core-rio.md#local-core-tool-discovery-and-invocation) for
tool authority and [Mission timers](../specs/interaction-model.md#mission-timers)
for lifetime, expiry, recovery and cancellation.
