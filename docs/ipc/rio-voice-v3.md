# Kiki Rio voice v3

[Schema](../../contracts/rio-voice-v3.schema.json) ·
[Wire profile](../../contracts/rio-voice-v3.json) ·
[Shared test vectors](../../contracts/fixtures/rio-voice-v3.json)

Kiki Rio, Frontend and Integration validate NDJSON messages by direction. Apply the
profile limits to the encoded line including its newline, decoded PCM frames and
complete utterance. Count decoded UTF-8 bytes for each prompt field.

Use version 3 in the opening `hello`. Clients translate a local PTT press into
`utterance_start`. Rio rejects unsupported versions and message types.

Rio publishes the result of any outstanding
Start or End before the first authoritative reconnect status. An open operation reports
its next available utterance ID.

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

The playback guard lasts through device drain, including the interval after
`output_done` and before `playback.complete`. Integration discards a fallback rejected
as `busy` and never retries it on playback completion.

A press after the client has sent `utterance_end` starts a new utterance with a fresh
ID. End, rejection and connection loss discard the pending audio. End invalidates a
late approval immediately.

Integration labels buffered fallback with its recipient class. Rio rejects it before
interrupting active direct input or an ongoing provider reply.

## Provider and client migration requirements

Both apps explicitly Start and End. PTT release ends the utterance. App exit
detaches the client. On reconnect, use Rio's current operation and next
utterance ID; wait for explicit Start if Rio is idle. Never resubmit prompts,
audio or commands during recovery.

An interruption describes the previous output. Use `none` when there was no
output to interrupt. For `position_estimated`, count response samples handed
to device playback, excluding queued samples. Rio asks the provider to retain
the heard prefix. For `position_unavailable`, remove just the interrupted
assistant item. Earlier exchanges remain in the provider conversation.

Block old audio before admitting the waiting utterance. Recover the local
audio path first if old output could still play. Use one deadline per history
correction. A matching acknowledgment releases the waiting utterance once.
At expiry, continue in the same usable provider session and mark correction
unconfirmed. A late acknowledgment only updates its original output. Require
a fresh Start only after unrecoverable provider session loss. Qualify these
paths against both live providers during migration.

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
