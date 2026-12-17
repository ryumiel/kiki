# Kiki Rio voice v3

[Schema](../../contracts/rio-voice-v3.schema.json) ·
[Wire profile](../../contracts/rio-voice-v3.json) ·
[Shared test vectors](../../contracts/fixtures/rio-voice-v3.json)

Rio supports deterministic fixtures and protected General conversation.
Realtime launches use enrollment or verified local supervision. Integration
supplies the Core activity and a protected native Frontend supplies Flight
Training. Protected profiles can also accept
[explicitly enabled LAN connections](rio-local-lifecycle.md#manage-protected-lan-access).
The provider setup and verification scope are documented for
[Grok Realtime Voice](../../kiki-rio/README.md#grok-realtime-voice) and the
[OpenAI personal route](../../kiki-rio/README.md#openai-personal-route).
See the [configured DCS route](../../kiki-rio/README.md#configured-dcs-route)
for its offline verification scope.

## Timer requests

“Remind me in five real minutes” uses the Kiki common tool
`start_real_timer` with `duration_seconds: 300` and an optional `reminder`.
The tool returns a timer ID. `cancel_real_timer` takes that ID. Real elapsed
time continues with DCS paused or disconnected. Timers belong to the active
voice operation and are discarded when that operation ends.

“Give me five minutes of mission time” uses `start_mission_timer` with
`duration_seconds: 300` and an optional reminder. Rio returns the ID used
by `cancel_mission_timer`. Without a qualified elapsed measurement the
start returns `unavailable`. Recovery never registers a failed request.

Rio applies the [mission timer rules](../specs/interaction-model.md#mission-timers).
A qualified positive rate permits a single wake-up for the earliest
deadline. Rio rechecks the shared clock at wake-up. Measurements can
also cross the deadline. Neither path polls Core. A reminder waits for
pilot input and ongoing output to finish. Cancellation removes unsaid
speech. Ending the voice operation drops all its timers.

## Conditional flight alerts

The shared DCS Activity uses [Rio-owned watches](../specs/interaction-model.md#condition-alerts).

“Tell me when we’re five minutes from the alternate” registers a watch
for that destination and a five-minute threshold. Core supplies the
estimated time remaining. If a current estimate is already within five
minutes, Rio queues the reminder immediately. Otherwise Rio waits for a
qualifying observation. Changes in groundspeed can bring the reminder
forward or delay it.

The first request calls `set_condition_alert` with `kind: "eta"` and
`threshold: 300` (seconds). Omitting `destination_id` binds the alert to
the current destination at registration. An explicit destination can use
the Core ID or a unique observed label. Rio returns the alert ID. Pass
that ID to update the condition or to `cancel_condition_alert`.

The pilot can change the destination or threshold of the alert, or cancel
it. Changing an alert preserves the aircraft’s steering selection. Alerts
belong to the current flight and voice operation. A missing estimate leaves
the watch pending until the destination can be observed again.

For “tell me when fuel drops below this amount,” Rio evaluates observed
fuel against the requested threshold in pounds. For “tell me about new
warnings,” the current indications establish a baseline. A warning that
stays on is announced once. After an observed clear, a recurrence can be
announced again. Spoken alerts wait for the pilot’s turn to finish.

### Flight notes and bookmarks

Integration keeps a conversational comparison point for the current voice
operation in the protected records path. An explicit request to retain a note
or bookmark for debrief stores the record under the Core sortie ID. A bookmark records the observed
mission time. An ordinary save receives confirmation; a request to record
quietly suppresses the spoken acknowledgement.

A touchdown note records when Core detected the landing. If the available
fuel sample was taken near touchdown, the record includes its signed time
offset in seconds. When event-time fuel is unavailable, the note can still
identify the observed landing. Fuel queried later belongs to the later time.

“Previous saved sortie” retrieves the preceding sortie with retained notes
in the current profile. A long history can return `next_offset`. Pass that
value as `offset` to continue the same sortie query. Repeating a mission gives its next sortie a distinct
identity. Follow the [flight note transfer procedure](../tools/integration-flight-notes.md)
to move the legacy Rio profile and enable the Integration writer.

### Deferred settings and interrupted checklist narration

A pilot can postpone a decision before choosing a setting. Rio interprets
the hold, later corrections, cancellation and release in the conversation.
It selects execution arguments when the pilot asks it to act. If several
requests could be meant, it asks which one. A separate request to start a
timer can take effect while a setting is still under discussion.

The current Core catalog and mission/player binding govern execution. If the
pilot interrupts after dispatch, Rio uses the actual outcome and available
cockpit readback. For example, it can report an already tuned frequency.
Queued and uncertain outcomes are reported as such. Rio never retries a
command to establish its result.

Pressing PTT interrupts narration through the normal audio path. Asking Rio to
wait leaves Core checklist progress alone. When a later request clearly refers
to the checklist, Rio calls `query_checklist_status` and reads the current
incomplete item, including any change since the interruption. A completed
checklist gets a completion report. Rio asks what to continue when the
conversation leaves the intended activity unclear.

A comparison request can use observed settings, and a handoff draft can use
the confirmed time and frequency. Both produce a reply to the pilot. Sending
the handoff requires a separate request to transmit.

## Protected entry

Protected General runs enrollment and reconnect on separate TLS 1.3
connections. Both use full handshakes with session resumption disabled. Provider
access begins on an explicit v3 Start after an authenticated reconnect.

### Initial enrollment

Use only ALPN `kiki-rio-enroll/1` for initial enrollment. TLS proves possession
of the presented leaf key. Treat its SHA-256 DER SubjectPublicKeyInfo hash as a
provisional pin until both peers complete the code proof. Clients send and
stage installation credentials only after mutual confirmation succeeds.

Use RFC 9383 SPAKE2+ with P-256, SHA-256, HKDF-SHA256 and HMAC-SHA256. The
password is the eight uppercase ASCII code characters with the display hyphen
removed. PBKDF2-HMAC-SHA256 uses the RFC 9383 password and role input encoding,
the raw invitation ID as salt, 100,000 iterations and 80 output bytes. Use
those bytes for RFC 9383 scalar derivation.

For the SPAKE2+ context, concatenate the following fields in order. Prefix each
with its byte length as an unsigned 16-bit big-endian integer.

1. ASCII `kiki-rio first enrollment v1`.
2. ASCII `kiki-rio-enroll/1`.
3. ASCII `SPAKE2+-P256-SHA256-HKDF-HMAC`.
4. ASCII `enrolling-client` and then ASCII `rio-host`, each as its own field and
   also used as the RFC 9383 participant identities.
5. The 16-byte invitation ID.
6. The 32-byte RFC 9266 TLS exporter using label `EXPORTER-Channel-Binding` and
   an empty context on this connection.
7. The 32-byte SHA-256 hash of the leaf's DER SubjectPublicKeyInfo.

Rio sends `invitation`, the client sends its `prove` share, and Rio responds
with its `verify` share and confirmation. The client checks Rio's confirmation
before sending `confirm`. Rio checks the client's confirmation and replies
with `confirm` status `ok` while the invitation can still be used. The client
can then send `enroll` on that connection. Rio rechecks the invitation and
consumes it with the first durable installation write. Rio closes the
enrollment stream after the result. Proof failures can close it without a
result. The attempt policy is in the
[shared conversation specification](../specs/shared-rio-conversation.md).

Use one UTF-8 JSON object per LF-terminated frame, up to 4,096 bytes including
LF, with unique lowercase keys. The
[protected pairing schema](../../contracts/rio-protected-pairing.schema.json)
defines the fields. Binary values use canonical unpadded base64url. Shares are
65-byte uncompressed SEC1 points and confirmations are 32-byte tags. An
enrollment carries the installation ID, credential, device and app labels and
the 16-byte routing identity `deviceid`.

### Saved reconnect

On every reconnect, check the saved pin before sending credentials. An identity
change leaves the saved pin in place. Use ALPN `kiki-rio-pair/2` or its
conversation variant and supply the saved routing identity. A successful
reconnect continues on the same TLS stream with the regular v3 `hello`. A
rejected or unavailable reconnect ends the stream.

When a saved credential is valid and its enrollment predates device IDs, a
version 2 reconnect gets `reenrollment_required`. Update old clients and use
one fresh code per affected installation. The explicit re-enrollment preserves
local settings and prompts. A compatible new client speaking to an older Rio
uses the original version 1 frame when selected by TLS. Current Rio uses the
existing `rejected` reply for version 1. A failed pairing exchange ends the
attempt.
The [Rio run guide](../../kiki-rio/README.md#protected-deterministic-rio)
describes private profile storage and recovery.

## Supervised Frontend admission

On Windows and macOS, **Run General Rio** starts the bundled Go child with a
private loopback listener. Frontend verifies that the established stream belongs
to its exact live child and uses that stream for v3. Go checks the reverse TCP
tuple on the accepted socket against the original live launcher before
registering the attachment or sending Ready. An unavailable process identity
or socket ownership check fails closed. This path uses the existing v3 frames.

Recover checks a new stream for the same running child and launch lifetime.
The new attachment waits for the previous writer to finish. Disconnect ends
the previous attachment's operation and cancels pending provider setup. A
recovered attachment requires an explicit Start.
Frontend stops local capture and command admission when retiring a launch.
The child observes retirement when its inherited stdin closes. If retirement
wins the admission race, Go creates neither an attachment nor a provider setup.
If Start was admitted first, retirement cancels setup and discards any late
result. Frontend confirms Stop after the exact owned child exits.
See the [packaged Frontend workflow](../../desktop/README.md#run-general-rio).

## Protected shared conversation

A protected client can offer ALPN `kiki-rio-pair/2+conversation/1` alongside
`kiki-rio-pair/2` and the corresponding version 1 identifiers for older hosts.
Rio prefers the newest mutually supported pairing version and the shared
identifier within that version.
The selected identifier determines the voice protocol after the same pinned TLS
and installation reconnect exchange. A peer that supports only the original
identifier uses the existing single voice attachment protocol.

The [shared conversation schema](../../contracts/rio-shared-conversation-v1.schema.json)
owns the additional frames. Both peers can advertise optional features in
their initial hello messages. Omission is equivalent to an empty list. Unknown
identifiers and an empty intersection still permit base conversation access.
A feature may use its messages only when both sides advertise its identifier.
The Rio reply can omit the list for a client that offers no features.
If an authenticated shared peer sends an otherwise valid hello with a different
voice version, Rio returns `hello_reply` with `result: "invalid"`, its own
`version`, the same request ID, and `reason: "unsupported_version"`. Rio closes
the stream before admitting the client to the conversation. The client uses the
two versions to identify the older side. TLS failure or EOF alone gives no
version information.

A shared client receives the v3 hello reply and status, then a
`conversation_snapshot` with the conversation ID, state, and sequence cutoff.
Replace the local conversation view on receipt. Rio sends each retained
`conversation_history` record in sequence order through the cutoff, then sends
`conversation_ready` with the same ID and cutoff. A single writer sends all
subsequent `conversation_event` frames in publication order. Sequence numbers are
decimal strings that increase for the lifetime of the Rio process, including
across conversation restart. A connection lost during recovery has to start
with a fresh snapshot. A slow connection can be closed independently.

Rio retains at most 4,096 history records and 8 MiB of encoded history frames,
including each frame's newline. It removes the oldest records first without
renumbering them. The snapshot fixes the ID, state, cutoff, retained records,
and required boolean `history_truncated` together. The flag becomes true when
Rio first removes a record from that conversation and returns to false when a
new conversation starts. A recovery already in progress keeps its captured
history and flag when later publications advance the retention window.

History and live transcript or outcome records populate the display. Audio
stays on the selected voice connection through the v3 media frames, and queued
command effects stay with their original executor. Snapshot and history
reception produce no playback or command request. Shared connections receive
transcripts and outcomes through the ordered stream.

Either shared participant can send `conversation_restart` with the displayed
conversation ID. Rio fences the old voice operation, clears history and activity,
and publishes a `restarted` event with a new ID and sequence. The `restarted` event
replaces the conversation on all subscribed clients. Rio acknowledges the request
after publishing the event. A request with an older ID returns `stale` with the
current reference and causes no restart. The voice connection stays selected
across conversation restart. Stop and process restart discard the live conversation;
pairings follow their existing lifecycle.

Only one attachment carries media. Rio selects a shared media attachment after
a compatible hello. Additional shared peers can receive history and live state
and request restart. Clients use shared operation state for display and require
admitted media readiness before recovering a local voice operation. Protected
admission, LAN disable, and installation revocation apply independently to each
connection. See the [shared Rio spec](../specs/shared-rio-conversation.md) for
the product acceptance and the [local lifecycle guide](rio-local-lifecycle.md)
for host management.

### Base definition authoring

`base-definition/1` is negotiated in the protected shared hello independently
of voice handoff, activity ownership, and native speech support. An enrolled
managed peer or a verified supervised peer can send a base definition request.
Realtime General requires an authorized definition. Before registration and
after retirement, Rio reports `definition_required`. A legacy attachment that
negotiates non-shared framing receives `protected_shared_required` in its v3
hello reply. Pair through a current native Frontend to use realtime voice.
Deterministic fixtures retain their non-shared transport. Rio reports
`activity_unavailable` on Start and new input when a selected client activity
is waiting for its owner or the owner disconnects. Select a fresh activity or
restart the conversation and supply a General definition.

One authenticated attachment authors the definition for a conversation. A second
registration conflicts while it is active. The same author can replace or
retire its definition using its current incarnation and expected revision.
Replacement returns a new revision within the incarnation. Explicit retirement,
attachment loss, enrollment revocation, and conversation restart retire that
incarnation. A subsequent author explicitly registers and receives a fresh
incarnation. A voice owner can use an active definition without becoming its
author. The neutral definition has empty instructions and no tools. The initial
output profile uses existing provider audio, and a definition can bind unique
aliases to the read-only conversation status primitive. Rio supplies the
primitive's argument schema and checks the bound alias and arguments at dispatch.

Protected peers can additionally negotiate `general-definition/1`. The common
native author supplies tool descriptions, bindings and the output profile.
General registration and replacement require empty instructions and no
source token. Rio rejects incompatible definitions with `definition_required`.
Rio ignores General Start prompts and preserves DCS prompt transport.
An attachment that loses the
registration race can use the current author's definition. It receives no
authoring authority.

The extended allowlist binds aliases to conversation status, activity list,
select and end, the capturing device clock, and elapsed timer start and cancel.
Rio supplies fixed argument schemas and applies the existing activity,
operation, and device publication checks. A bound clock uses the device
publication captured at input admission and reports unavailable if that
publication is missing or has changed. A response can invoke only an alias
offered by its captured definition. Activity mutations check the selection revision from
that admission. Retirement closes unclaimed clock and saved-program calls and
prevents late model proposals from ending the voice operation. Already claimed
device calls settle against their original operation. A replacement affects
later admissions. Peers negotiating only `base-definition/1` retain status-only registration.

Rio captures the immutable definition when it grants input and returns the
matching fact to the author over its protected attachment at that point. The
turn identifier is a decimal unsigned 64-bit value. The fact is outside replay
history. General admission facts carry no settings or preference tokens.
An admission records the snapshot bound to accepted input. Provider execution
and playback have separate evidence. The [shared conversation schema](../../contracts/rio-shared-conversation-v1.schema.json)
defines the request, reply, and admission frames.

### Shared General settings

Rio owns the [General record](../specs/shared-rio-conversation.md#general-response-detail)
from first startup, independently of registration and negotiation.
Restore reestablishes tool bindings and leaves the record intact.
Use `general-settings/1` only when both protected shared hellos advertise it.
After `conversation_ready`, any explicitly paired connection with a current
valid enrollment can read all three fields and submit version-checked edits.
This includes directly paired third-party modules. Pairing is the trust
decision. App labels have no effect and there is no separate editor role
or host designation.

Check enrollment on each read and again at write commit. Deny unpaired,
supervision-only and revoked connections even if they claim a known app
name or offer the feature. Keep replies private to the requesting connection,
outside snapshots, history and logs. Return only General fields and protocol
metadata. This access grants no control over device settings, provider
credentials, voice, definition authoring, Activity ownership or tool execution.

| Frame | Contents |
| --- | --- |
| `general_settings_get` | A fresh `request_id` using the base request ID range. |
| `general_settings_put` | A fresh `request_id`, the last read `expected_revision` and the complete `settings` object. |
| `general_settings_reply` | Echo `request_id` and return `result`. Only `ok` includes `revision` and the full committed `settings`. Other results are `invalid`, `forbidden`, `conflict` or `unavailable`. |

Require exactly `user_profile` and `ai_persona` (UTF-8 strings, each at most
2,048 bytes, empty clears, no NUL) and `response_detail` (`brief` or
`detailed`). Reject malformed fields, duplicates and unknown keys without
partial application or truncation. Use a fresh opaque revision (32 lowercase
hex digits from 16 random bytes) on initialization and every accepted write.
Compare for equality only within the pinned Rio. Conversation IDs, definition
revisions and admission facts cannot substitute for this token.

Serialize writes with reads and input grants. Validate the request and
compare the expected revision under that ordering. A stale writer gets
`conflict`. Atomically persist all fields and the new revision in Rio's
private store, publish that snapshot to admissions, then acknowledge.
An earlier grant keeps its [captured instructions](../arch/rio-boundary.md#general-configuration).
A definite storage failure leaves the old snapshot intact. If commit status
is uncertain, suspend affected grants and return `unavailable` until durable
state is recovered. Reload before serving after restart. Initialize defaults
only for a new store. Never reset unreadable or corrupt data silently.

Refresh on editor open, focus, explicit reload and reconnect. Keep dirty
or offline drafts and their original base revision separate per pinned Rio.
On conflict show both versions and require explicit reconciliation and save
against a fresh read. On timeout, disconnect or uncertain outcome, show
unconfirmed and read again from the same Rio. Matching values confirm current
state only. Never claim the lost write succeeded, retry automatically or
carry drafts to another Rio. Ignore replies from retired connections.

The [shared schema](../../contracts/rio-shared-conversation-v1.schema.json)
and [wire examples](../../contracts/fixtures/rio-shared-conversation-v1.json)
cover this feature. For a client check, select the `general_settings_`
examples, negotiate the feature and read first. Substitute the returned
revision in the example update. Read again on a second paired connection,
verify the acknowledged snapshot, then reuse the original revision with
a fresh request ID and expect `conflict`. Do not send settings frames outside
this negotiation. Clients that still publish General prompts must update.

### Session-private model tasks

A protected, device-enrolled attachment can negotiate `session-private-model/1`
when Rio has an isolated model executor and platform credential support. The
capability works independently of local speech synthesis, voice selection, and
activity features. A client submits a frozen text input, reads its status, or
cancels it through the same attachment. The [shared conversation schema](../../contracts/rio-shared-conversation-v1.schema.json)
defines the request and reply frames.

The attachment incarnation, logical conversation, and increasing task sequence
identify each admission. A second attachment querying the same sequence sees
only its own records. Rio keeps the most recent 64 terminal records in memory.
An identical submission within that window returns the retained state. A
changed payload conflicts, and an older sequence outside the window expires.
Rio has one private executor slot, so a new request receives `busy` while the
slot is occupied. Admission rejections leave the sequence available for retry.

Voice End and activity changes leave private work running. Attachment loss,
enrollment revocation, conversation restart, and service shutdown retire the
scope. A `cancelled` reply confirms that Rio has closed dispatch eligibility for
that task. A `claimed` receipt means the executor acquired the task before
that point. On cancellation or timeout, delivery to the provider may remain
unknown, and the slot stays occupied until the executor exits. Rio preserves
the first terminal state and discards later results. Retirement also closes
write eligibility for queued replies from the retired scope. The executor receives
only the submitted text and a result envelope. Replies stay on the originating
attachment and are outside public transcripts, playback, and replay.

The submit limits are 8,000 UTF-8 bytes for instructions, 16,000 for input,
and 60 seconds for the deadline. Results contain up to 16,000 UTF-8 bytes.
The enclosing line limit also applies.

The [native Markdown inspector](../getting-started.md#private-markdown-summaries)
limits its frozen UTF-8 projection to 12,000 bytes. Git commit and blob identifiers
stay on the client as provenance. The blob identifier determines freshness
against the client's latest successful refresh. The source grant gates both
submission and display, and the client requests cancellation on revocation.
The original attachment and conversation still govern dispatch and result
delivery.

### Voice handoff

Shared peers negotiate `voice-handoff/1` in the existing hello exchange.
The destination sends `conversation_voice_select` when the user selects
**Use voice here**. It sends a connection-local request ID, the displayed
conversation ID and the latest voice revision. Its authenticated attachment
identifies the destination. Both the current owner and the destination must
support the feature for a transfer. A paused slot has no source participant.

Rio sends each participating attachment its role in `conversation_voice_state`
after recovery, after conversation restart and when ownership changes. The role
is `owner`, `observer` or `paused`. The process-local voice revision changes on
ownership changes. Role and selection reply frames use the attachment writer
and consume no shared event sequence numbers. Check both the current
conversation and voice revision before acting on a selection reply.

Rio makes the decision in its voice owner loop. `conversation_voice_select_reply`
correlates the request with the current conversation and revision. An active
utterance, reply or media transition yields a busy reason. Rio never queues a
selection for later. An idle successful transfer fences the old attachment,
updates the role and acknowledges the destination before accepting new media.
The destination must confirm its local media with the existing `media_ready`
exchange. An owner disconnect pauses shared voice until another explicit
selection. Shared history, provider permissions and already-bound calls keep
their existing owners.

The first accepted shared voice Start sends the local DCS prompt pair in
`prompt_sets.dcs` and an empty object in `prompt_sets.general`. Rio retains
the DCS snapshot through rejoining, local edits and voice handoff. Restarting
the conversation clears the snapshot while preserving voice selection and
[shared General settings](#shared-general-settings). Without handoff, the
existing Start prompt field carries DCS prompts only.

### Character audio and video

A protected General Frontend can offer `character-av/2` and the legacy
`character-av/1` alongside `voice-handoff/1`. Rio selects only the version
configured by the operator. A URL ending in `/character-av/2` selects v2.
Other paths retain v1. An unsupported version leaves Voice Only available.
Rio discovers one service from the operator's `KIKI_CHARACTER_URL` (WSS with
a trusted certificate) and `KIKI_CHARACTER_TOKEN` (at least 32 characters).
Use `KIKI_CHARACTER_CA` for a dedicated PEM trust root. Keep credentials in
the Rio process environment. Missing or invalid settings disable the feature.
Only configure a trusted processor. It receives the response audio, final
assistant transcript when available, and the device SDP including ICE candidates.

The [shared schema](../../contracts/rio-shared-conversation-v1.schema.json)
defines the additional messages. The current voice owner sends
`character_subscribe` with the displayed conversation and voice revision and
a fresh 32-digit lowercase hexadecimal session ID. Rio opens one authenticated
WebSocket per subscription with the configured bearer token. It sends `open`
with the negotiated version and that session ID. The service returns `offer`. Rio relays
`character_offer` and converts the owner's `character_answer` to `answer`.
Both SDPs include gathered ICE candidates. The service sends `ready` and Rio
relays `character_ready`. The service sends WebRTC A/V directly to the owner.

The [v2 frame table](../../contracts/character-av-v2.json) defines the
persistent exchange. Keep the socket, peer and both tracks through idle time,
response completion and PTT interruption. The operation ID remains fixed.
Each speaking context names a new increasing positive output ID and sample
offsets restart at zero. Independent `state` updates carry `idle`, `listening`
or `thinking`. The [legacy exchange](../../contracts/character-av-v1.json)
retires the subscription on completion or interruption.

The publisher echoes the operation ID (v2) and positive output ID
in both progress events and the exact original final count in `drained`.
On transport loss Rio interrupts at the latest owner estimate, or removes
the unheard item if the position is unavailable. The next PTT waits for
the correction. Closing the socket also cancels the publisher.

Rio selects a ready session at the first eligible General response frame.
Other outputs keep Voice Only for their whole lifetime. Rio sends the
service a speaking `context` and contiguous Voice v3 `output_audio` frames.
The owner receives `character_audio` sample ranges instead of PCM. The
service receives `output_done` with the original final count and optional
`transcript`. No semantic intent is inferred from speech. Rio relays
`playing` and `drained` as `character_playing` and `character_drained`.
Only the device reports playback. A service drain cannot complete a turn.

In the desktop Frontend, enable Character during an active protected General
conversation as its voice owner. Selecting Character uses the WebView system
audio output. Voice Only retains the native device selection. One media element
plays the synchronized tracks.

Character playback uses the same best-effort standard as native PCM playback.
The receiver estimates progress in original 24 kHz samples from its local
media clock and observed audio activity. Timing uncertainty is acceptable.
Speaker-level acoustic measurements and exact one-to-one mapping between
source and received samples are outside the scope of implementation and
acceptance testing, including future integration and network trials.

In v2, advancing idle RTP alone
cannot start an estimate. The receiver waits for a rise in decoded audio
energy during the output. Quiet lead-ins can delay the estimate and a fully
silent response can time out. The first observation includes at most
one preceding poll interval. At confirmed drain the moving media clock can
bridge up to two missing 40 ms intervals at the tail. A short response can
also finish if its entire duration fits in the observed media time since
the last audio update, within two polls and at most 250 ms. Completion requires
the matching input end and a reported count equal to the declared final
sample count. This equality checks message consistency. Reset the estimate
per output.
Unavailable playback positions follow the normal Voice v3 rules.
A lost publisher or receiver stops the current response. The next response
uses native PCM unless a fresh subscription is ready. No prefix is replayed.
Leave, owner loss, operation end and connection loss terminate the session.

In v2, PTT mutes the element and Rio fences queued frames for the interrupted
output. The publisher acknowledges `cancel` with `cancelled` after clearing
that output and switching to silence. Rio relays `character_cancelled`.
The receiver waits for at least 160 ms of quiet decoded audio with advancing
media time and RTP on the same audio source before `character_resumed`.
Both messages name the session and interrupted output. The element stays
muted while PTT is held. Missing confirmation prevents reuse. A new response
starting before confirmation stays on native PCM. If progress stalls for
five seconds the receiver leaves. This heuristic cannot certify silence at
the speaker.
Discard stale reports and media. Never replay a partial output on a new route.

### Command confirmation default

The optional identifier `command-confirmation-default/1` allows a paired app
to query and change the Rio host's default confirmation for saved commands. It
works on both a shared media attachment and a shared observer. Send
`command_confirmation_default_get` with a request ID. To change the setting,
send `command_confirmation_default_set` with a request ID and a JSON boolean
`value`. Rio rejects these frames on a connection without the negotiated
feature. A paired connection that advertises no common feature still receives
the base conversation frames.

The correlated `command_confirmation_default_reply` has `result: "ok"` and
the stored boolean, or `result: "unavailable"` without a value. A missing
stored value resolves to `true`. An explicit `false` persists across Rio
restarts. The setting is host-wide and shared with the host-local CLI. Read the
current value after a write whose outcome could not be confirmed.

### Device capabilities

The optional `device-capabilities/2` feature uses the existing shared
conversation ALPN. Rio advertises it in response to a device-aware, authenticated
peer that offers it. A peer without the negotiated feature continues to use the
base conversation and any independently negotiated features.

The device and Core publication families select v2 independently. A peer offering
only a retired publication feature keeps its base conversation but cannot use
that family. A retired publication with a unique valid request address receives
an invalid reply without changing the active set. ACKs, calls, results and the
shared conversation protocol retain their existing message names.

Each v2 publication requires a `context` object alongside the entire catalog.
It has at most eight capability-identifier keys. Values are nonempty display
strings of up to 128 Unicode code points, without control characters. The
accepted publication ID covers both context and tools. Treat context as
provider-attributed data; context conveys no authority and is omitted from
peer availability broadcasts. Duplicate IDs or function names within one set
invalidate the entire replacement.

After hello, an eligible installation can send `capability_publish_v2` with a
`request_id` and the entire `capabilities` array. Each descriptor has a
provider-scoped stable `id`, boolean `readOnly`, and one complete Rio function
`tool` with a name, description, and parameters. This version supports closed
parameter objects with up to 16 named string, boolean, number, or integer
properties. Capability IDs, tool names, and parameter names use 1–64 ASCII
letters, digits, underscores, or hyphens. Integer values are limited
to ±2,147,483,647. Every required property must be declared. A publication
can contain up to 16 descriptors with distinct IDs. An empty array withdraws the installation's
capabilities. Rio accepts the entire publication or preserves the prior set.
The correlated `capability_publish_reply` returns `ok` with a Rio-assigned
`provider_id` and `publication_id`, or `invalid` for a rejected publication.
A superseded attachment gets `unavailable` if it tries to publish.

Desktop and Integration replace their complete device catalogs on the current
shared attachment. Each publisher waits for the reply to its outstanding
snapshot and then sends the latest local revision if it changed. A rejected
snapshot leaves Rio's prior catalog intact. The executor checks the local
revision before using an accepted publication. Withdrawing and restoring the
same definition requires a fresh acceptance. A new connection negotiates
features and publishes its initial catalog again.

The local clock's UTC offset is display context. An unavailable clock is
omitted, and a changed offset triggers a replacement. Integration keeps its
device and verified Core publications independently authorized and queued
through voice operation resets. Windows Desktop can answer a negotiated
saved-catalog refresh with the accepted revision of its local catalog.

The authenticated enrollment owns the provider. An independently connected
module uses its own pairing. A device ID groups installations for routing.
It grants no execution permissions. The provider ID identifies the current
attachment's provider. A new negotiated attachment for that enrollment
retires the old provider's dispatch and result authority and requires a new
publication. Disconnect or revocation withdraws the affected registrations.
Roles and naming claims in publications confer no Core authority.

The shared writer sends `capability_availability` immediately after
`conversation_ready`, using the same recovery cutoff. Changes send a full
replacement view. A conversation restart sends the refreshed view immediately
after its ordered restart event. The availability frame carries the
`conversation_id` and consumes no base `seq`. Publications whose projected
view would exceed the existing NDJSON frame limit are rejected atomically.

Rio sends `capability_invoke` only to the selected provider's original
attachment. The frame carries the conversation ID, a nonzero decimal call ID
of up to 19 digits, provider and publication IDs, capability ID, named arguments,
and `read_only: true` for the base feature.
The provider checks its current publication, real definition, arguments, and
local permissions before acting. It accepts each call ID at most once on an
attachment. Return `capability_result` with the same conversation, call,
provider, and publication IDs and either `executed` with an output object or
`rejected` without an output. Stale or duplicate results cannot settle a call.

An explicit real-world time request in OpenAI-backed General or DCS uses
`read_device_clock` with an empty argument object. The capture attachment must publish this read-only
function. An executed result contains only `local_time`, an RFC 3339 timestamp
with UTC designator or numeric offset. If its clock is unavailable, Rio
reports unavailability for that capture device. Rio never reroutes that
request on voice handoff. Mission-time behavior belongs to the activity path.

The Desktop voice client and Integration's direct voice connection publish
their own clock after shared recovery on every negotiated attachment. Each
reads its local wall clock when a call matches the current conversation and its
acknowledged provider and publication. The attachment ignores duplicate or
out-of-order call IDs and sends each result on the same protected writer.

Rio withdraws queued invocations when their publication changes. If the
original attachment is lost after a write could have reached it, or the
result deadline expires after such a write, the outcome is finally
`unknown`. An invocation proven unsent is unavailable. The existing
conversation outcome record carries settlement metadata. Snapshot, history,
and reconnect never invoke a provider or play earlier audio. Conversation
restart retires old calls and prevents their results from entering new history.

### Feedback Outbox

Rio serves the optional `feedback-outbox/1` extension. Follow the [Feedback rules](../specs/feedback.md#shared-outbox)
for user intent and disclosure.

#### Admission and identity

Use the protected shared connection. A successful mutual offer enables these
frames after snapshot admission. Omission on either side leaves Feedback
unavailable and base conversation intact. Send no probe or fallback write.

```json
[
  {
    "type": "hello",
    "request_id": 1,
    "version": 3,
    "optional_features": [
      "feedback-outbox/1"
    ]
  },
  {
    "type": "hello_reply",
    "request_id": 1,
    "version": 3,
    "result": "ok",
    "mode": "general",
    "reason": "version_accepted",
    "optional_features": [
      "feedback-outbox/1"
    ]
  }
]
```

Every explicitly paired installation with a valid enrollment and negotiated
support can list, read, check status and submit. This includes Frontend,
Integration, observers and directly paired external modules. Pairing is the
trust decision, including for existing pairings. Explain whole-Outbox access
at pairing and to existing users before upgrade. No additional designation
or app-label check applies. Reject unpaired, supervision-only, unnegotiated
or revoked access before lookup. A module without its own pairing cannot
inherit another installation’s access. This feature grants no control of
other tools or device settings and no external forwarding.

A paired client is trusted to send a form only on explicit user submission.
For voice Rio binds the tool offer to an admitted user turn. Read-only tools, page content and media ownership cannot
authorize a report. Recheck pairing at admission and delivery. Drop stale
replies on both ends after disconnect, revocation or host change. An admitted
write can still finish.

Use the shared positive integer `request_id` per client request. Match the reply
type, ID and live connection. Send replies privately through the shared
writer without history events or conversation sequence numbers. Separately,
`intent_id` is the durable request ID for forms and text. Intent and record IDs are independent
random 128-bit values encoded as 32 lowercase hex digits.

Encode every Feedback request and reply as compact UTF-8 JSON. Escape
only characters JSON requires, using short escapes where available.
Leave `<`, `>` and `&` literal. The 65,536-byte line limit includes the
terminating LF. Check encoded size separately from the Markdown limit.
A client must be able to read any accepted original in one reply.

#### Conversational input

For a form or typed request the client creates a random `intent_id` before
dispatch and retains it with the pinned Rio identity. Submit either the
form below or a single nonblank `text` field up to 16,384 UTF-8 bytes.

Voice uses ordinary [v3 input](../../contracts/fixtures/rio-voice-v3.json).
General and shared DCS admit one [Primary Memory request](../specs/rio-memory-sources.md#explicit-changes-across-activities)
per operation and utterance. The provider supplies the observation.
Only the Memory publisher can confirm local storage. A delayed transcript,
duplicate terminal or playback handoff cannot start a second save.
Voice recording needs no Outbox negotiation and produces no new
`feedback_voice_result`. Earlier Outbox receipts remain queryable.

A form submits directly even without an active voice operation. Typed input
uses one [private text turn](../../kiki-rio/README.md#independent-text-turns)
on OpenAI or Grok, including for observers before voice Start. The text
interface accepts up to 16,000 UTF-8 bytes. Longer wire-valid inputs return
`too_large` without inference. Rio sends only the sender’s current input and
eligible preceding text or clarification from the same session. Only
`memory_change` for adding feedback to Primary is offered. An ordinary answer returns `ignored`. No
separate intent inference or tool continuation runs. Private input and
results stay out of shared history and restoration. The saved observation
is subject to ordinary Primary access rules.

For a confirmed local commit, submit and status return
`{"type":"feedback_submit_reply","request_id":2,"result":"committed_local","sync_status":"sync_failed"}`
with the matching reply type and request ID. Omit `sync_status` unless the
user also requested synchronization. The example confirms a local save
despite transfer failure. Only `pushed`, `pulled` and `up_to_date` confirm
sync. A lost transfer outcome is `unknown`. Never issue a second save or
transfer on replay. If local storage fails or is held, skip sync and
return an error without a receipt. No Outbox ID applies.

Rio binds the Primary job to the host and intent and records a SHA-256
digest of the LF-normalized input that completed the request. Before
dispatch, the host ledger binds this digest and the destination digest
to the intent. It contains no copy of the text or Primary document.
Check earlier bindings before inference. A replacement Primary cannot
receive an old request. If the original result cannot be verified,
return `unavailable`. When the worker that claimed a fresh intent
exits before staging, including on checkout lock timeout, mark the
binding as rejected. Submit and status return `error` with `not_found`
for a rejected intent. The client can then start a new request. Never
replay the rejected one. An existing job, unreadable job evidence or a
lost worker outcome cannot establish rejection. A new form does not
wait for a Primary save or receipt check.

Verify a committed result against the registered branch history. Changed
input conflicts. Status returns `pending` while the typed request is
active. It never repeats inference or dispatch.

For voice, OpenAI receives the offer on the response. Grok receives it
before the audio commit that starts its automatic response.
A driven Activity owns response decisions and cannot accept a separate
General chat request. With a busy, absent or incompatible model, typed
requests return `error` with `unavailable`. Deterministic playback and
owner-controlled voice turns without an offer keep their normal replies.
No report or reservation is created. Tool arguments must
fit the 2,048-byte provider call limit, with at most 2,000 observation
characters. Use a form for longer observations. Never convert chat to form submission automatically.

A status request selects exactly one key, either the original voice pair
or the form or text intent ID. Never derive keys from wording. Reuse the
same binding across duplicate calls. Keep only the key and pinned host
for recovery. Never automatically replay input or transfer it to another Rio.

For `needs_observation` prompt for the missing fact without reserving a
file. Check that the answer on the same attachment supplies the missing
observation for the pending report. Keep the same intent for text. An unrelated
turn, an independent report, restart or disconnect retires clarification.
Recover an uncertain outcome by status only. Inspect the list if the
binding is lost.

#### Request and reply examples

This separate form scenario starts after hello. Each adjacent pair shows
two frames. Race request 6 with request 2 on the original connection.
After losing reply 2, use request 5 on a fresh connection to the same Rio.

```json
[
  {
    "type": "feedback_submit",
    "request_id": 2,
    "intent_id": "9a13bfe7815c4980aa22e63d6ce128ef",
    "title": "Settings",
    "observation": "Panel went blank."
  },
  {
    "type": "feedback_submit_reply",
    "request_id": 2,
    "result": "saved",
    "record_id": "2b930ec948fe435ea88ed416e2830b07",
    "created_at": "2026-12-12T03:04:05Z"
  },
  {
    "type": "feedback_list",
    "request_id": 3,
    "limit": 1
  },
  {
    "type": "feedback_list_reply",
    "request_id": 3,
    "result": "ok",
    "items": [
      {
        "record_id": "2b930ec948fe435ea88ed416e2830b07",
        "created_at": "2026-12-12T03:04:05Z",
        "title": "Settings"
      }
    ],
    "next_cursor": null
  },
  {
    "type": "feedback_read",
    "request_id": 4,
    "record_id": "2b930ec948fe435ea88ed416e2830b07"
  },
  {
    "type": "feedback_read_reply",
    "request_id": 4,
    "result": "ok",
    "record_id": "2b930ec948fe435ea88ed416e2830b07",
    "markdown": "# Settings\n\nRecord: 2b930ec948fe435ea88ed416e2830b07\nCreated: 2026-12-12T03:04:05Z\n\n## Observation\n\nPanel went blank.\n"
  },
  {
    "type": "feedback_status",
    "request_id": 5,
    "intent_id": "9a13bfe7815c4980aa22e63d6ce128ef"
  },
  {
    "type": "feedback_status_reply",
    "request_id": 5,
    "result": "saved",
    "record_id": "2b930ec948fe435ea88ed416e2830b07",
    "created_at": "2026-12-12T03:04:05Z"
  },
  {
    "type": "feedback_submit",
    "request_id": 6,
    "intent_id": "9a13bfe7815c4980aa22e63d6ce128ef",
    "title": "Settings",
    "observation": "Changed."
  },
  {
    "type": "feedback_submit_reply",
    "request_id": 6,
    "result": "error",
    "reason": "conflict"
  }
]
```

- **Form submit** requires a nonblank single-line title (up to 256 UTF-8 bytes)
  and nonblank observation. Optional nonblank `expected` and `steps` strings
  and a same-store `corrects` record ID are the only additions. Rio validates
  that reference. Reject unknown fields. Normalize CRLF and CR to LF, reject
  other C0 controls except tab and reject invalid Unicode. Nonblank requires
  a scalar outside the Unicode `White_Space` property. Preserve remaining
  text.
- **List** accepts `limit` from 1 to 50 and an optional opaque `cursor`
  (1–256 printable ASCII characters). Return at most that many saved summaries in
  descending durable commit order. Pass a non-null `next_cursor` unchanged
  with the same limit. Bind it to the store, attachment, first page high
  water mark and last returned position. Exclude later inserts. End with
  null, including for an empty list. Restart from page one on invalidation.
- **Read** accepts only a record ID besides framing. Return the complete
  verified Markdown as one string. No paths, directory access, range reads,
  staging files or partial text. Missing IDs return `not_found`.
- **Status** looks up one intent without writing. For Outbox records, submit and status
  return `saved` with record ID and UTC time only after durable completion.
  `pending` means reserved, `unknown` means no reliable outcome. Neither
  carries receipt fields. Status never composes or retries a report.
- All four operations use `result: "error"` plus only a bounded `reason` on
  failure. Use `invalid` for malformed fields, `too_large` for excess bytes,
  `conflict` for changed intent content, `invalid_cursor` for stale or
  foreign pagination, `not_found` for absent records, `denied` for missing
  authority and `unavailable` for storage errors. Close an unauthorized
  stream if a reply is unsafe. Never expose paths or internal exceptions.

#### Persistence and recovery

For the Outbox, Rio's serializer produces the exact read example above, substituting the
title, Rio-assigned ID, UTC creation time (whole seconds) and observation.
Insert optional `Corrects: <id>` directly after the Created line. Append
optional Expected and Steps sections in that order using the Observation
heading and blank-line pattern. End with one added LF. Count every byte,
including headers, separators and final LF. Accept 16,384 bytes and reject
16,385 without truncation. Use UTF-8 without BOM.

Serialize admission per Rio store and intent. Atomically reserve normalized
fields, ID, timestamp and exact bytes before any file write. Compare fields
as well as bytes using the winning metadata. Concurrent equals join or
replay. Different content conflicts even while pending. Publish a flushed staging file without replacement, ensure
durable publication, verify final bytes and commit the receipt before
listing, reading or acknowledging. Originals are immutable.

| Fault injected | Recovery on the same Rio |
| --- | --- |
| Before reservation or status unknown | No proof of success. Inspect the list. Never automatically resubmit or recompose. |
| Disk failure or restart after reservation | Hide debris. Resume only from the durable reservation with identical bytes. |
| Crash after publish | Verify the final file against the reservation and complete the receipt once. |
| Lost reply after commit | Reauthenticate, negotiate again and query status. Return the same verified receipt. |
| Changed file or missing acknowledged original | Withhold success, report unavailable and require inspection. Never replace or recreate it. |

#### Contract handoff

The [shared schema](../../contracts/rio-shared-conversation-v1.schema.json)
and [bidirectional fixtures](../../contracts/fixtures/rio-shared-conversation-v1.json)
cover negotiation and private frames. The [registry](../../contracts/README.md)
records Rio serialization and the desktop bridge. From `kiki-rio`, run
`go test ./internal/voice -run TestFeedbackSharedRestart -count=1` to replay
a form submission and verify same-host recovery across a restart.
See the [desktop acceptance matrix](../specs/feedback.md#cutover-acceptance).

### Shared activity selection

Paired shared peers can negotiate `activity-selection/2` in hello. Both a
media owner and an observer can send `activity_request` to list, start, or
end an activity. General conversation remains available. DCS and Flight
Training share one optional selection. The activity decision uses the
requesting installation's registered device for local preference. Voice
handoff keeps the selection, and conversation restart clears it.

Rio replies with `activity_reply`. A successful list sends a full
`activity_state` next on that attachment. Rio also sends the full state after
shared recovery and on changes. Mutations compare the current conversation ID
and selection revision. Only selection changes advance `activity_revision`.
Availability changes advance `state_revision`, so an offline Core does not
prevent End with the current selection revision. The receiving app applies
state only for its current conversation, discards older revisions, and
applies an identical repeated revision once. On lost state or a lost reply,
read the current snapshot with list. Do not replay activity mutations.

In the paired Frontend Conversation view, both the media owner and an
observer can select an activity or end the selected module by name. This ends Rio's DCS tools and continues the shared conversation in
General. It leaves the simulator, mission, Core, Integration, local PTT, and
shortcuts running. OpenAI-backed cockpit voice on a negotiated attachment uses
the same Rio selection and keeps the voice owner when DCS ends.

The extension uses the shared writer and consumes no base event sequence
numbers. Connections that did not negotiate it keep their existing frames.
See the [shared conversation schema](../../contracts/rio-shared-conversation-v1.schema.json)
for the frame shapes and the [product spec](../specs/shared-rio-conversation.md)
for selection and simulator readiness rules.

### Client-provided activity

A protected General attachment can negotiate `client-activity/1` with
`device-capabilities/2`. The owner publishes read-only descriptors with
`activity_scoped: true`. Rio excludes these descriptors from the general
device tool catalog and capability availability. Module registration binds an
activity ID, definition revision, instructions and allowlisted capability IDs
to the owner's acknowledged publication. It grants no execution authority.

The owner sends `client_activity_request` to **register**, **select**, then
**start**. Selection claims the shared activity slot. Start returns a new
incarnation and retires any earlier media operation. Start the voice operation
separately to use the active definition. **Release** clears an unstarted
selection. **End** retires the incarnation and its media operation. Publication
replacement, owner disconnection and conversation restart also retire the
incarnation. Explicit selection and Start are required after owner replacement.

The **context** operation updates one activity scope using increasing revisions.
An empty detail withdraws the scope. Rio captures the revision when admitting
a turn. The update never requests provider generation or playback. If the
superseded scope is in use, Rio retires the old media operation and queued
output. **Private task** invokes an allowed read-only module capability and
returns its result to the requester without a public outcome or provider turn.
The protocol does not expose private model generation.

Rio checks the active incarnation, publication and captured scope before
admitting and sending a tool call. The invocation carries the incarnation,
definition revision and captured scope revision. The owner returns the
existing correlated `capability_result` using the original call identity.
Rio limits encoded activity result objects to 4 KiB. A larger result settles
as unknown. Already dispatched calls can settle under the original identity. Retired results cannot
resume a provider turn or publish a private result into the conversation. The
native worker sends invocations to the module through a bounded channel so the
shared media loop can continue. The module owns cancellation of work it has
already accepted.

OpenAI and Grok consume the same activity tool definitions through their
existing realtime adapters. Version 1 supports one response continuation for
a read-only tool. The deterministic provider can exercise one zero-argument
tool and return fixture PCM after settlement. Its PCM does not depend on the
result content. Rio associates voice work for a driven activity with its active owner
incarnation, including on a General listener. The registered owner publication,
current operation and media epoch must still authorize dispatch. Existing clients
can continue using `activity-selection/2`
without negotiating the module protocol. The shared conversation schema
defines the request, reply and invocation frames.

#### Activity owner tasks and playback facts

The paired General audio executor negotiates `client-activity-model-audio/1`
with peers that also negotiate activity owner and output support. A protected
driven activity may declare up to eight output profiles with distinct IDs.
Each profile selects a supported executor and declares its display role. The
`model_audio` request identifies the profile and carries the same operation,
media epoch and turn fences as speech. Rio bounds instructions to 8,000 UTF-8
bytes and input to 16,000 UTF-8 bytes. Role Voice requests can identify their
declared profile at speech or preview admission.

Model audio uses the common public slot. The terminal reply binds the output
ID and generated transcript. Exact measured playback earns a separate
`played` fact. The shared transcript keeps `speaker` as the actor and
delivers `speaker_role` to negotiated peers in live events and replay.
Playback interruption fences delivery first. Rio settles any provider history
on the session that generated the item before dispatching another request in
that profile. A correction failure makes that session unavailable. The
`public_output` model option continues to carry text deltas.

A paired General peer can negotiate `client-activity-owner/1` on top of
`client-activity/1` when Rio provides private model and speech adapters.
Register with `driven: true` to own the activity's response decisions.
Other clients can still act as the selected media device. This path uses the
same register, select, Start and End admission as a read-only module. An owner
that only hosts the activity can also negotiate `client-activity-observer/1`.
An authenticated observer is ineligible to acquire the media slot even when
private model or speech adapters are unavailable. Integration can keep this
observer connection for negotiated Feedback without activity model support.
Its empty publication binds
only the activity owner and can coexist with the same enrollment's device
publication. Reconnecting either role leaves the other role's authority intact.

Rio sends `client_activity_fact` to the bound owner in connection order.
A `media` fact names the current `operation_id` and `media_epoch`, or omits
`operation_id` while media is unavailable. A `turn` supplies the finalized
text and turn number. The owner sends `model` or `speak` with the current
incarnation, operation, media epoch and turn. Turn `0` allows opening speech
before the first user turn. Rio admits one private model request in each lane
(`primary` and `advisory`) concurrently and returns bounded JSON privately.
A `speech_admitted` fact confirms the reservation before synthesis begins.
Speech uses Rio's output writer and returns the assigned `output_id`. Admitting
a newer capture revokes the previous turn's speech authority and cancels its
primary lease, including when the new capture is aborted.

With **client-activity-output/1**, a primary model request can opt in using
**public_output**. Rio forwards bounded, correlated **model_delta** facts
to the activity owner. The owner may validate a complete phrase and send
**preview** with the originating model request ID. Rio synthesizes the
phrase and can deliver PCM before the model completes. The advisory lane
continues to return only its private terminal result. For driven registration,
Rio can require the displayed activity revision and an idle selection before
changing the registration.

After a matching successful model terminal, the owner may send **finalize**
with the preview request ID and full approved text. The text must start
with the played prefix. Rio synthesizes the remaining text into the same
output and completes it. The **speech_admitted** and **played** facts identify
the preview request. An **interrupted** fact identifies the same request and
its accepted playback position when the current delivery stops. A preview
alone cannot complete playback or earn
credit. A mismatched terminal retires the preview. Interruption, End or
media loss fence both the model and synthesis and discard their late output.

An owner can report a required model or result failure with `fault`, bound to
the same incarnation, operation, epoch and turn. A current fault or required
speech synthesis failure retires the incarnation and reports owner unavailability.
Loss of the required voice provider or expiry of an authorized delivery also
retires the incarnation. The delivery deadline covers complete measured playback.
An interrupted or stale response earns no playback credit.

Only a `played` fact credits a reservation. Rio sends it once after the
matching output terminal is written and all samples have been played in the
current media epoch. The fact carries both `request_id` and `output_id` and
the verified sample count. Partial or retired playback cannot create this
fact. End and replacement revoke queued work as well as result delivery into
the current drill. A negotiated `activity_state` can carry
`unavailable_client_activity` after the selected owner is lost. Explicit
selection and Start are required to start a new drill.

### DCS Core relay

Integration can negotiate *core-activity-registration/1* together with
*client-activity/1* and *scoped-relay/1*. Rio acknowledges the combined
feature only for a protected attachment with a Core relay grant. Integration
then includes its activity ID, definition revision and instructions as
**activity_definition** in each Core publication. Integration snapshots the saved user profile and persona at attachment and
includes them in the immutable definition. Each publication gets a fresh
definition revision. Scoped instructions allow up to 8192 characters. The same publication carries
the module's availability, context and capabilities. Rio uses the registered
instructions only for a turn bound to the selected current Core publication.
The protected launcher requires the combined profile. An old publisher or
activity viewer offering the previous profile receives an invalid hello with
reason `upgrade_required`. Integration rejects a peer missing the new activity
and relay profiles. A missing grant cannot be replaced by a feature offer.
General-only attachments remain independent. Upgrade Rio and native peers
together. Before rollback, settle pending calls on the original owner or
record unknown, then replace both binaries. No storage migration is needed.
The Frontend and protected Integration main windows share the activity controls.
Integration reads the latest authenticated activity snapshot through
**get_integration_activity** and uses the same **client_activity** command as
Frontend. Integration sends selection and End on its existing protected
attachment using *activity-selection/2*. Admission matches the displayed
connection, conversation and selection revision. Integration can send End
while its protected attachment waits for a replacement Core runtime. A lost
reply or state hides the controls until a correlated List returns current
state. The verified relay retains Core invocation and result authority.

`scoped-relay/1` is negotiated independently of activity selection. Rio
requires a trusted grant bound to the active Integration enrollment before
advertising it. Ordinary pairing and general device capability publication
do not grant Core authority. Builds without a configured grant source do not
negotiate this option. A grant scopes one logical Core and the currently
authenticated Integration attachment owns its independent provider.

Integration verifies the local Core it runs and publishes its complete
capability set and opaque context, including an unavailable initial context,
with `core_relay_publish_v2`. A rejected body with a valid request address returns
`invalid` and preserves the last accepted publication. An invocation uses the publication and the same
attachment. Integration checks the original runtime and mission binding at
the actual local write. Core remains responsible for executing and validating
its requests. Rio holds no alternate Core route or credential on behalf of
this registration. Result acceptance matches the conversation, provider,
publication and call, and applies only to its pending invocation.

Integration can include `instruction_refs` in the DCS Activity definition.
For example, the [shared conversation contract](../../contracts/rio-shared-conversation-v1.schema.json)
accepts this definition inside the publication.

```json
{
  "activity_id": "dcs",
  "definition_revision": "00000000000000000000000000000001",
  "execution_profile": "scoped-relay/1",
  "instructions": "Use the registered tools.",
  "instruction_refs": [
    { "source": "flight", "path": "brief.md", "role": "assistant" }
  ]
}
```

Omit the array when no guide is required. Integration sends references only.
Use a repository-relative Markdown path with a nonempty filename stem and
forward slashes. Empty components, `.`, `..`, `.git`, backslashes, colons,
NUL and line breaks are invalid. Rio also checks the local checkout before use.
An incompatible peer must fail publication without retrying a reduced
definition. This extension has no separate feature negotiation. On Start,
Rio checks the [local grants and required set](../specs/rio-memory-sources.md#activity-instructions)
and replies `unavailable` on failure. A reconnect must retain the same
references for an active selection. End the Activity before changing them.

Integration and Rio can additionally negotiate `core-relay-notices/1`.
Rio offers both [condition tools](#conditional-flight-alerts) when the
selected DCS Activity declares the qualified World Model fields and the
requester has action authority. Rio checks the current operation, Activity,
publication and caller again on each call. Observation access alone grants
no action rights. Before the first Snapshot or during resynchronization,
set and replacement return `unavailable` without changing watches or
deferring a request. An authorized caller can still cancel an owned watch.
When the mission is active without a verified player epoch, Integration
sets the World Model `player` to `unavailable`. Rio keeps the tools visible
but cannot arm watches until the next verified player publication.
Publication retirement also cancels selected speech awaiting provider audio.

Rio evaluates up to 64 watches per operation. Condition alerts and scoped
record notices share 64 pending positions in arrival order. Real and mission timers
do not count toward this limit. A suspended alert waits for verification
while eligible reminders can proceed. When a position opens, Rio admits
a retained match. At capacity it coalesces repeated warnings for the same watch and
retains the first matching sample of each one-shot until space opens.
Cancellation and replacement discard the previous pending speech.
[Registration and lifetime](../specs/interaction-model.md#registration-and-lifetime)
defines the scope and recovery rules. A restart loses watches and pending speech.

Condition requests never use `core_relay_invoke` or `core_relay_notice`.
If a provider advertises either condition tool, Rio replies `invalid`
before accepting any part of that publication, including bundled records
and observations. The connection and other valid publications remain intact.

Rio opens a notice scope for record delivery on the selected publication
and active operation. Each notice carries the scope and an increasing
sequence. Rio acknowledges selection before speech starts or reports
that the shared queue is full. Scope retirement discards queued
notices. A late notice or call cannot affect the next operation.

Integration negotiates `core-relay-records/2` on the protected notice route.
It publishes flight notes and timer operations as module capabilities. A
capability can declare `read_continuation` for bounded read followups or
`notice_discard_digest_argument` to correlate a result with its queued notice.
For digest-backed cancellation, Rio derives the notice ID from the first 16
SHA-256 bytes of the string argument, rendered as lowercase hexadecimal.
Retiring the record binding clears pending landing capture.

The existing optional feature list carries `rio-mission-timers/1` when
both peers support Rio ownership with records and the World Model.
Without mutual support Integration omits and rejects both timer tools,
and Rio ignores legacy timer offers. Flight notes remain available.

Start and cancel carry the current notice scope. Integration checks the
verified Core write gate and returns `{"timer_authorized":true}` on success.
This reply permits one change in Rio. Core creates no timer and Integration
queues no reminder. Rio rechecks the calling turn, operation, publisher,
publication and mission before committing the change. A new publication
for the same verified run can resume timers after a fresh Snapshot.
A seat change ends the old condition watches. A Core instance change
leaves mission continuity unknown.

Integration assigns a fresh opaque context to each verified binding incarnation.
Seat or mission changes and returning to a prior binding each advance the
transition revision. Rio pins deferred input to its original attachment,
source, publication and scope. The provider marker follows the authenticated
owner, source and transition revision. A validity change alone produces no
transition. The notice delivery scope remains independent.

Integration stamps a verified snapshot before releasing its read result.
Within the original publication Rio applies only newer observation revisions.
Equal revisions must carry identical validity. For example, after revision
`"8"` arrives, a late read from `"7"` cannot restore the older map. Rio
checks every read's `observation.dependencies` against the current tokens
and matches its `context_scope_id`. An unrelated token change leaves the
answer usable. A missing proof, changed dependency or retired scope prevents
dependent playback. See the [shared examples](../../contracts/fixtures/rio-shared-conversation-v1.json)
and [Core tool read contract](core-rio.md#validity-of-a-tool-read).

The current Integration definition tells the model when to use the mission
clock or flight-status tool. Its result declares availability. A current
clock result carries a 24-hour display string. A v2 read belongs to its turn.
It expires before the next input, and its pending speech retires when the
original scope is superseded. Already-sent actions settle against their
original calls.

Rio captures the selected Core publication and eligible device reads before
committing the voice input. OpenAI receives the captured function schemas on
the response. Grok receives a session update before its automatic response,
including an empty tool list when the last provider withdraws. Aliases are
unique within the offered set and resolve to the original publication for
that response.
Integration derives the aircraft label from associated Lua observations for the
current player. The mission clock remains available for an active mission with
unknown aircraft. A qualified aircraft adds flight status, and a variant
supported by the F-14 checklist profile adds checklist actions. Fresh panel
state that conflicts with the observed type suppresses aircraft-specific tools.
A slot or aircraft transition retires the local catalog revision. Integration
checks that revision again under the world read lock at local submission,
including when the final aircraft has the same label as a prior publication.
Provider context is attributed display data. Generic device reads default to
the capture device; a remote read requires a uniquely named device.

Core tool availability follows the current verified publication. Each write
settles under its original identity. Read results retire with their
publication and expire from model history before the next input.

Integration distinguishes temporary observation loss from confirmed mission
absence locally. Either yields an `unavailable` publication without dependent
tools. Rio retains the selection. A verified recovery publishes a fresh
scope. A disconnected selected source appears `offline`.

On Core loss, Integration closes local dispatch before sending withdrawal.
On the same attachment it sends `core_relay_withdraw` with the current
publication ID. Rio disables that Core and settles all pending calls for its
retiring instance on the attachment, including earlier publication revisions.
It preserves confirmed results, rejects proven-unsent calls, and records
possible writes with missing outcomes as unknown once. Rio sends the
correlated `settled` receipt after these outcomes are recorded. Integration
can publish a freshly verified replacement only after that receipt. Losing
the attachment retires its dispatch and result authority before any new
attachment publishes. Reconnect and recovery never replay invocations.

During a local Core restart in the same Integration process, Integration keeps
the negotiated attachment after retiring that runtime's Core and media. It
withdraws media readiness and submits any known Core results before withdrawing
the Core. A replacement runtime uses fresh local audio admission. Integration
closes the attachment if a partial frame makes retirement unsafe or Rio's
settlement receipt fails to arrive. Recovery then authenticates and negotiates
on a new connection.

### World Model exchange

Integration offers `world-model/2` alongside Core Activity registration.
Version 1 peers cannot accept the extra leaf metadata or an unknown rate.
A mixed pair keeps Core Activity registration and existing Core routes.
It exchanges no World Model definition or observations.
The [shared conversation contract](../../contracts/rio-shared-conversation-v1.schema.json)
defines each direction. The live DCS source supplies `flight.altitude` in feet
and `mission.elapsed_s` in seconds when verified for the current capture.
The registered Juliet (`mission.local`) and Zulu (`mission.utc`) groups each
carry a `date` and a `time`. The current Export cannot attest the calendar
basis, UTC offset or rate. Their verified examples use replay inputs.
Rio evaluates registered watches after each applied update.
The [Core projection](../../crates/kiki-api/src/world_model/condition_samples.rs)
supplies independent evidence for storage. The live definition includes
`fuel` in pounds from one qualified Lua capture, `selected` as a destination
ID and `destination.name` and `destination.eta` (minutes) per stable ID.
Each `warning` uses its panel control ID and retains its own continuity.
An absent component invalidates total fuel. Zero remains a measurement.

Core supplies the observation time and continuity proof for each ETA
using the inputs that contributed to that estimate. A distance display
or stored coordinate can disappear and return between relay reads.
The affected ETA carries a break even when its value is unchanged.
Integration forwards the proof without reconstructing the calculation.

`destination.complete` reports coverage for `ownship_route` and
`terrain_airfield` separately. A complete family can remove a target.
Unavailable or truncated input invalidates prior rows without asserting
deletion. Steering slots and tuned channels have no removal roster.
If a whole family cannot fit in the line budget, it loses coverage as a
unit. When deletions and replacements cannot fit together, Integration
sends deletion Deltas first and marks affected families incomplete until
the replacement arrives. Reconnect and seat changes start without inherited rows.

The [Rio condition adapter](../../kiki-rio/internal/voice/condition_inputs.go)
reads one verified store version per applied batch. It checks the DCS
Activity's field types, sources, units and target bindings. Each input
keeps its own sample time and continuity proof. For example, a Delta
can invalidate Lua fuel and update B to 5.125 minutes (307.5 seconds).
A retains its own estimate and evidence. An unknown selection leaves
both IDs available, even when both display names are Port.

Within one verified operation, compare Core instance, Activity, mission,
generation and player before carrying watched IDs across publications.
A fresh Snapshot resets warning baselines. Only a complete family can
prove a watched ID absent there. A Delta deleting the name row records
removal separately from any replacement under the same ID. A null ETA
alone leaves membership intact. The [native replay](../../kiki-rio/internal/voice/world_model_test.go)
checks warning A returning ON after a break while B stays continuous.

1. Negotiate a separate versioned optional feature in the protected shared
   hello on each verified `scoped-relay/1` attachment. Require both peers
   to select the same supported version and retain the existing grant.
   Without agreement, send no extension frames and keep existing routes.
2. Bind the model to the authorized provider, attachment, Core instance,
   publication ID and revision, Activity, context incarnation and declared
   coverage. Validate its definition and revision before accepting its
   initial Snapshot. Until then Rio has no current model values. A new
   definition or binding retires old state and pending updates.
3. Replace the complete declared scope atomically on a verified Snapshot.
   Apply a Delta only to its named definition and exact base state version.
   Advance to the result version in the same operation. Reject foreign or
   retired senders before comparing versions. Ignore stale results and
   duplicates. On a newer Delta with a missing base, suspend that scope
   and request a fresh Snapshot from its current publisher. Resume only
   from a complete, current response. Keep the last accepted version as a
   floor within the publication. Never repair a gap with later Deltas.
4. Withdrawal, grant loss or disconnect immediately stops dependent use.
   Discard pending sends and estimates. Even when the mission survives,
   reconnect negotiates again and starts with a new Snapshot. Silence
   alone cannot distinguish a stopped publisher from unchanged state.
   The first profile adds no heartbeat, history replay or inactivity expiry.

An available `core_relay_publish_v2` can register one `world_model`.
The Core instance, mission ID and generation identify the run. Player revision
and context scope fence seat changes separately. The Activity definition
revision names the tree. Each new accepted publication replaces the store.
The provider, publication and definition revision on every extension frame
must match this attachment. A publication without a model retires old data.

The tree covers all declared singles and the full target set per targeted
leaf. Each segment excludes dots. Flatten up to eight levels into at most
128 fields. Require a finite positive `max_delta_hz`. DCS uses 10 Hz.
Integration samples on the existing relay tick and flushes coalesced changes
using monotonic time. The first Delta can follow a Snapshot immediately.
Ordinary Deltas wait one full interval after the preceding successful Delta
submission. The [input completion exception](#input-completion-and-scope)
can shorten this interval. Runtime
retirement drops unsent observations before flushing completed results.
Rechecking an unchanged value and proof leaves its original time intact.

Integration sends `world_snapshot` with `complete: true` or `world_delta`
with a base and a list of deleted field and target pairs. Each frame
carries a positive result version through 2^53 − 1. Each row contains
field ID, target ID or null, typed value or null for invalid, observation
time in monotonic milliseconds since local sampling began, source continuity
proof and a break flag. Lua proof combines a source generation and a field continuity counter
from the [Core capture](../../crates/kiki-api/src/world_model/samples.rs).
A source without a qualified capture supplies null with proof
`lua:unavailable` and time zero. The adapter receipt time precedes queueing. A delayed capture cannot extend freshness. Cache reads never refresh sample time. Never compare times across Core instances.
Apply deletions before rows, so a returning target can retain both events.
For target removal list each affected targeted leaf. Keep at most 1,024 rows
and 1,024 deletion keys per baseline under the existing line limit.
Integration renews the baseline before a Delta would exceed the cumulative
deletion limit. A Snapshot with pending destination deletions marks
destination coverage incomplete and withholds destination members.
A pending radio deletion withholds only that channel. The next paced
Delta carries the deletions before restoring membership.
Incomplete Snapshots and inconsistent batches suspend use. Rio sends
`world_resync` for a fresh complete baseline. Independent readers retain
their version cursor and replace their cut on a newer baseline.

The shared DCS tree includes `aircraft` and numeric `seat` from associated
Export state. The [producer evidence](vaicom-dcs-udp.md) distinguishes a real
zero from an unknown seat. A new player starts without prior cockpit samples.
`power` is a DCS-BIOS estimate. `wow` requires the complete weight-on-wheels
observation. Each boolean can independently become null and recover to false.
Flight phase is absent.

The targeted `radio.recipients` roster uses one-based positions in the
observed radio array, excluding intercom entries without renumbering.
Each row replaces all callsign and category pairs on that frequency.
An empty array proves no matches. When a candidate's primary frequency
is unavailable, a matching alternate confirms membership on that channel.
Membership on other channels remains unknown. Unknown coverage, a truncated source,
an invalid label or a list beyond the 256-pair or frame budget invalidates
the row. Only an observed radio list can prove channel removal. Reconnect
replaces the baseline. These observations grant no tool access.

The optional `world_model.context` array selects unique normalized single
string, number or boolean leaf IDs. The optional `channel_roster` names a
targeted roster leaf. Reject unknown or unsuitable references at registration.
The shared DCS publisher selects `aircraft`, `seat`, `power` and `wow`, with
`radio.recipients` for radio input. When the tree defines aircraft, Rio
omits its old display copy even if the observation is missing. An absent
or empty selection adds no common data. Rio quotes descriptions, units
and values, keeping field IDs and source proofs private.

In the [shared replay](../../contracts/fixtures/rio-shared-conversation-v1.json),
`world_delta` replaces channel 1's A and B with B and C while channel 2
retains D. `world_condition_changes` follows `world_unconfirmed_rate`. Fuel recovers to
zero pounds. Selection moves to B while A loses its ETA. Both destinations
keep the name Port and B retains its previous six-minute ETA. Warning W
arrives active with a break, so readers cannot infer a continuous OFF to
ON transition. The fixture exercises the store independently of live source
availability.

A leaf can declare a `source`. A `clock` leaf carries a numeric value and
rate per real second. An optional nonnegative `tolerance` opts into linear
projection in field units. For elapsed seconds, `[3600, null]` is a
measurement without a rate, `[3600, 0]` is paused and a null row value
withdraws the measurement. With the same known rate, Integration sends
a correction only when the absolute residual against the last sent
anchor exceeds one second. Rate changes always refresh the anchor.
Calendar evidence loss invalidates only the dependent rows.

Rio's [clock reader](../../kiki-rio/internal/worldmodel/clock.go) keeps
the measurement and timestamp intact. A caller can supply the matching
observation instant in Rio's monotonic domain and its uncertainty,
including unaccounted queueing and transit. Without a verified mapping,
rate or tolerance the reader returns the measurement alone. Otherwise it
reserves the full tolerance for corrections the producer may suppress and
adds the timing uncertainty times absolute rate. Any additional timing
error exceeds that budget. An exactly mapped delay adds no error.
The bound assumes the stated rate continues. A measured residual needs
a later measurement in the same continuous scope. The live relay supplies
no monotonic mapping. It delegates [mission time](#mapped-query-completion)
when the result contains a measurement. [Mission timers](#timer-requests)
use measured elapsed values directly. Without a qualified mapping they
wait for another observation before advancing.

Retain `core_relay_observation_validity` for existing read proofs and
`core_relay_withdraw` for publication retirement. See the [shared replay cases](../specs/world-model-observations.md)
and [consumer boundary](../arch/rio-boundary.md#world-model-consumers).

#### Condition replay

`TestWorldModelNativeReplay` in the [receiver tests](../../kiki-rio/internal/voice/world_model_test.go)
checks the Rust publisher against Rio across negotiation, merged changes,
resynchronization and reconnect with a different seat.

Use the [Rust fixture](../../crates/kiki-runtime/src/application/integration/verified_core_relay.rs)
`replay_integration_condition_alert` with the [Go test](../../kiki-rio/internal/voice/core_relay_notices_test.go)
`TestIntegrationConditionNoticeNativeReplay`. Supply the native runtime
test binary through `KIKI_TEST_CORE_REPLAY_BINARY` so the test runs.

1. Apply the Rust Snapshot with Checkpoint selected at six minutes.
   Register a 300-second ETA watch through Rio and verify silence.
2. Apply the four-minute Delta during pilot input. Verify that speech
   waits and Rio selects exactly one alert reporting 240 seconds.
3. Repeat the update and send it again after Activity end. Expect no
   additional speech. The fixture exchanges no condition tool invocation
   or notice with Integration. Run the [three native replays](../../kiki-rio/README.md)
   and verify a separate pass for each.

### Mapped query completion

The [Core relay](#dcs-core-relay) carries the [common query result](core-rio.md#query-result-migration)
on every read. Local completion still requires verified clock mappings.

1. Use the captured descriptor when validating Core results. Both Rio
   paths check the [public envelope and clock keys](../../kiki-rio/internal/corewire/query_result.go)
   before delivery. A legacy display, extra key, invalid date, empty partial
   or populated stale result fails the call. A verified report of expiry
   passes through unchanged. The [clock examples](../../test-data/core-query-clock.json)
   exercise the same values in both languages.
2. The [publisher](../../crates/kiki-runtime/src/application/integration/world_model/clock.rs)
   registers a private `query_mission_time` subtree only for that read-only
   capability in DCS. Each result leaf names its source from the
   [Activity mapping](core-rio.md#mission-clock-projection). Rio checks
   the complete set, types, units, source names and empty arguments.
   Without the subtree, dispatch goes to Core. The model sees the same
   public tool and result on either route.
3. The [DCS instructions](../../kiki-rio/internal/kikiapp/core_interaction.txt)
   require a fresh query and verified values. Keep actions, timer
   registration and cancellation, and immediate post-action verification
   on their existing paths.

The [wire examples](../../contracts/fixtures/rio-shared-conversation-v1.json)
`clock_query_definition` and `clock_query_snapshot` show the additional
rows. In order, `coverage` assesses elapsed, local time, local date, Zulu
time and Zulu date. A plus sign confirms a value, a minus sign confirms
absence and `xxxxx` reports expiry of the whole source. For example,
`+----` with elapsed `[2,null]` reports only two measured seconds.
`phase` preserves the fractional second of the verified time bases.
It is independent of the integer UTC offset.

Each change sends the entire group at one version, timestamp and
`mission_clock` token. These rows use zero correction suppression.
The regular `mission.elapsed_s` anchor retains its one-second suppression.
A missing assessment, split version or mismatch with the current proof
requires delegation. The [reader](../../kiki-rio/internal/voice/mission_query.go)
requires a verified monotonic mapping for any populated result. The
observation age plus mapping uncertainty must fit within Core's
[two-second source lifetime](../../crates/kiki-core/src/world_model_types.rs).
A silent connection cannot extend it. Delegate once when freshness
is uncertain. Never use receipt time as the observation instant.

For a fresh measurement without a rate, return the measured value.
A confirmed pause keeps that value fixed. Integration sends the whole
query group again on a new capture timestamp, even if the value repeats.
This renews evidence for a pause and corrects a moving projection.
Reusing a cached sample never advances that timestamp. A replay longer than the source
lifetime needs fresh observations with their own mappings.

#### One call and one result

Freeze turn context at input completion. For example, the first request
may show the approved aircraft label and offer `query_mission_time` with
empty object parameters. Compare the complete offered name and argument
sets across the local and delegated query paths. The recorded clock-only
publisher lacks the timer feature, so exclude both legacy timer offers.
Keep the model catalog within the limit of 16. No extra local tool appears. Resolve an
offered alias such as `clock_2` only through that response's captured
descriptor. An identically named tool from another publisher cannot use
this mapping.

At invocation recheck the original conversation, Activity and generation,
authenticated publisher and connection, publication version, mission and
player scope, original tool ID, read grant and arguments. Use the latest
coherent sample for that call. For example, a turn captured at 3600 s
followed by a call three real seconds later at rate 2 reads 3606 s.
Neither request nor model result includes field IDs, mappings, source
tokens, rate or unapproved fields. For an elapsed-only source the model
sees the query result `{"status":"partial","data":{"elapsed":3606}}`.

| Situation at dispatch | New Core calls | Completion |
| --- | ---: | --- |
| Eligible mapped read with current proof of full, partial or empty result | 0 | Complete locally |
| Missing required mapping, reception gap, resync, uncertain time or missing local proof with valid original route | 1 | Use the original Core result alone, including any failure |
| Revoked grant, changed target or retired publication | 0 | Suppress the result, never redirect |
| Revoked after sending, late or duplicate reply | 0 more | No new disclosure or second settlement |

Use the [common call lifecycle](../../kiki-rio/internal/calls/progress.go)
and the same deadline and turn read budget for either route. Keep DCS
routing and proof in the [relay adapter](../../kiki-rio/internal/voice/core_relay_service.go).
Retire deferred calls without dispatch. A dispatched call can still settle
after retirement without authorizing playback. Preserve the
original call ID, trace and transport outcome separately from R. Direct
HTTP returns R. For an observed read the transport carries R in its data
slot beside observation. Build that same pair internally for local
completion. Validate context_scope_id, dependency tokens and prior proofs
against current validity before releasing R. When the supervised Core also owns
the provider connection, the transport checks that owner at write time.
For a separate Core, the writer checks the original attachment and its
enrollment under the selected grant before releasing mission time.
A live pilot connection alone cannot authorize release. Never fabricate a proof from
a field value. Consume the observation wrapper once and put R directly in
the existing tool outcome's data slot. Consumers read R.status and R.data
once on either route. Settle once, retain the proof for playback and
withdraw dependent audio on invalidation. Only the original provider can
settle an actual relay invocation.

#### Clock replay for local reads

Use the [clock projection](core-rio.md#mission-clock-projection) fixture.
Anchor elapsed, rate and both calendar bases to the same observation.
Project only elapsed using the [World Model exchange](#world-model-exchange).
Apply the resulting elapsed difference to Core-qualified time bases
with their fractional phase, floor to whole display seconds and carry
days independently. Never extrapolate a string. Delegate if phase is
insufficient, or if a known date cannot be resolved across midnight.
A proven absent date simply stays absent. Pause fixes the value. Neither
a stable validity token nor an estimate renews source freshness.

Replay with exact monotonic mapping, continuous fresh evidence and zero
additional uncertainty except where stated. Supply fresh proof throughout
long intervals. Each row compares a direct Core reference at the call
instant with the Rio result. Times below are Juliet on January 1 and
Zulu on December 31 unless marked. Both paths expect current with all
five keys except where indicated. Letters denote fixture anchors. Match
their scope and dependencies, even if successive anchors share a token.
Counts exclude the reference.

| Real seconds | Event and proof | Core and Rio elapsed, Juliet / Zulu | Core calls |
| ---: | --- | --- | ---: |
| 0 | Snapshot A at 3600, rate 2 | 3600, 00:30:00 / 21:30:00 | 0 |
| 3 | A just before pause, then B paused at 3606 | 3606, 00:30:06 / 21:30:06 for both calls | 0 |
| 8 | B still paused, resume C at rate 0.5 | 3606, 00:30:06 / 21:30:06 | 0 |
| 12 | C before correction | 3608, 00:30:08 / 21:30:08 | 0 |
| 12 | Corrected D at 3609.1, rate 2 | 3609.1, 00:30:09 / 21:30:09 | 0 |
| 13 | D advanced | 3611.1, 00:30:11 / 21:30:11 | 0 |
| 14 | Verified expiry E | stale, empty, no display | 0 |
| 15 | Disconnected, no grant | No admissible call or proof | 0 |
| 16 | Fresh authorized call before Snapshot, Core proof F | 3612, 00:30:12 / 21:30:12 via Core | 1 |
| 18 | Snapshot F from 16 at rate 1 now received | 3614, 00:30:14 / 21:30:14 | 0 |

For an independent midnight run use elapsed 1799 at real 0 and rate 1.
At real 0 and 1 expect 23:59:59 on December 31 then 00:00:00 on
January 1, with Zulu 20:59:59 then 21:00:00 on December 31. Repeat
from elapsed 12599 for Zulu midnight while Juliet remains on January 1.
Expect zero calls with decisive fresh evidence and one with ambiguous
carry. Repeat with unknown rate requiring projection or 600 ms unmapped
delay at rate 2. Each requires one call under unchanged authority.

Compare unrounded mission seconds at invocation against the declared
±1 s target, excluding speech capture and playback delay. Budget suppressed
corrections, anchor uncertainty, accumulated rate error and credible
rate-change notification lag. For the ordinary one-second suppression
anchor even a further 0.01 s bound requires delegation. For the dedicated
query rows the full second is available for bounded timing error.
At real 12 an alternative Core sample of 3609 versus 3608 is within
tolerance, with a one-second display difference. The 3609.1 correction
above replaces the anchor. Record unexpected late changes separately.
At a pause at elapsed 3600.8, an unseen 100 ms delay at rate 4 gives
3601.2 versus 3600.8, a different displayed second within target.
At rate 8 and 200 ms it gives 3602.4, a 1.6 s breach. Record zero calls
if the earlier evidence qualified, one if the risk was already known.
The ordinary 10 Hz limit spaces Deltas by at least 100 ms. An input can
bring a correction forward. Neither rule bounds delivery delay. Timers
evaluate their own evidence without calling this tool.

For each replay compare Core-only and mapped runs with the same provider,
inputs and call times. Record first-request and tool-result bytes and
tokens separately, Snapshot and Delta counts and bytes over the run,
and invocation-to-validated-result latency including delegation. Log
publication wait and transit separately for delayed changes. Compare
public JSON structurally, check proof and dispatch counts separately,
and report actual tolerance misses even when the admission estimate passed.
Cost measurements never select the live route.

### Saved programs

Protected General peers may also negotiate `saved-programs/1` with
`device-capabilities/2`. A provider publishes a saved program using the
existing descriptor and a `saved_program` policy. The policy supplies the
local device's spoken label, confirmation preference, success criterion and
feedback mode. A saved program is writable and Rio sends its invocation
with `read_only: false` only to a provider with the negotiated feature.
The device label helps select among authenticated registrations. Rio filters
saved descriptors out of the projection sent to peers with the base feature
alone. The `saved-shortcuts/1` feature requires `saved-programs/1`. Only
attachments that negotiate both features can publish, see, or invoke shortcut
descriptors. Rio applies the same filter during recovery. Optional messages
retain the existing recovery order and use no shared sequence number.

The optional `saved-catalog-refresh/1` contract requires saved programs on the
v2 device family. Normal turns use the accepted catalog without a refresh.
After an explicit request misses, or the executor rejects it with
`definition_changed_before_execution` and certifies zero execution, permit one
refresh and fresh resolution. A pending request uses `saved_catalog_refresh`
with request and conversation IDs. Its reply carries the same request ID and
either `current` with the accepted publication ID or `unavailable`. Bind the
reply to the original attachment, conversation and outstanding request.
Re-resolve permissions and confirmation. Unknown action outcomes never replay.

The Windows Desktop provider reads the current account's
`%LOCALAPPDATA%\Kiki\SavedPrograms\commands.json` on its protected
attachment and checks for edits while connected. A valid save or atomic
replacement publishes the complete device catalog. Removing either file
withdraws its tools. A malformed or unreadable file retains its last accepted
definitions, and the executor checks the source again before each dispatch.
A refresh request rereads both negotiated files and reports the accepted
revision only after successful validation and publication. Each enabled record selects a local executable and binds named
inputs to separate argument slots. For example:

```json
{
  "device": "Office PC",
  "feedback": "spoken",
  "programs": [{
    "id": "flight_log",
    "description": "Save a flight label",
    "executable": "C:\\FlightLog\\flight-log.exe",
    "allow_paired_invocation": true,
    "confirmation": "inherit",
    "success": "completed",
    "arguments": [
      { "type": "fixed", "value": "--" },
      { "type": "named", "name": "title", "value_type": "string", "required": true }
    ]
  }]
}
```

The example assumes the chosen program supports `--` as an option terminator.
See [Windows program approval](../specs/shared-rio-conversation.md#status-queries-and-custom-commands)
for what happens when the executable changes or moves.

The provider validates the configuration, path and input values before process
creation and passes arguments separately. A changed saved definition makes the
published invocation unavailable until the provider reloads it.
Individual commands opt in explicitly. Named types are `string`,
`boolean`, `number` and `integer`. The per-command `feedback` can replace
the file's default with `spoken`, a preset `sound` or `quiet`.

Register shortcuts in `%LOCALAPPDATA%\Kiki\SavedPrograms\shortcuts.json`.
Use the same device label as `commands.json` when both files are present.
Each shortcut uses the same ID, description, opt-in, confirmation and feedback
fields as a program. The record supplies one to eight distinct Windows
virtual-key codes in press order. The provider releases the keys in reverse order.
This file registers Ctrl+F8 for the flight recorder:

```json
{
  "device": "Office PC",
  "shortcuts": [{
    "id": "toggle_recording",
    "description": "Toggle recording in the flight recorder",
    "allow_paired_invocation": true,
    "confirmation": "always",
    "keys": [17, 119],
    "target_executable": "C:\\FlightRecorder\\recorder.exe"
  }]
}
```

Omit `target_executable` to send to the current foreground window. An absolute
executable path selects a unique eligible window of that application. Windows
posts key messages to that window without activating it. A missing or ambiguous
window fails the command. Windows controls access on both paths. Foreground
input checks the destination's integrity before dispatch. Targeted delivery
depends on the app accepting window keyboard messages. Apps that require
hardware input or system modifier state may disregard those messages. Rio never
receives the registered keys or executable path, and the shortcut takes no
invocation inputs.
A shortcut binds the selected executable identity when its definition loads.
If only the executable at that path changes, the existing registration refuses
dispatch. Editing its configuration or reconnecting binds the target again.

In OpenAI-backed General, describe the action in your own words and name a
device if you want a specific provider. Rio follows the
[saved-command behavior](../specs/shared-rio-conversation.md#status-queries-and-custom-commands) for choosing a
registration from the request and conversation, and asks when the intended
action, target, or inputs are unclear. The model nominates a command and
arguments. Rio checks the nomination against the matched pilot turn and the
authenticated registration. The confirmation policy is `always`, `never` or
`inherit` from the current Rio default. With confirmation required, the requesting Integration or
Desktop receives an audible read-back of the command, inputs and target.
After that playback completes, the same voice attachment can respond
“confirm command” or “cancel command.” Rio checks the committed input item,
current operation, delivery epoch, voice revision, registration, arguments
and policy. It requires confidence evidence covering the exact final ASR
transcript. An unclear response prompts another read-back while the request
is current. Handoff, reconnection, retirement and restart fence old approval.

For saved programs, an executed result has a single `output.status` of
`started` or `completed`, matching the configured criterion. The former
confirms process creation. The latter requires exit code zero observed before
the provider's deadline. Known refusal or failure returns `rejected` with
a bounded reason. When the provider cannot confirm the configured criterion,
it returns `unknown` with `start_unconfirmed` or
`completion_unconfirmed`. If an invocation may have reached the provider
and its result is lost, Rio reports an unknown outcome and settles it once.
Neither timeout nor recovery invokes the saved program again. Confirmed
success uses the chosen feedback, while refusal, failure and unknown outcomes
remain visible in the shared conversation.

A shortcut descriptor and its successful result use `dispatched`. Success
confirms Windows accepted all key events for delivery. A partially submitted
shortcut returns `unknown` with `dispatch_unconfirmed`. Rio keeps the existing
shared outcome envelope and treats a lost shortcut result as a final unknown
outcome. A partial foreground dispatch can release keys from that dispatch
while keeping the outcome unknown.

## Voice stream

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
the input is aborted. Integration sends buffered fallback with
`recipient_class`, the press-time `ptt_channel` and the resolved zero-based
`radio_index`. The TX slot can differ from the physical array position.
For Radio input from the selected Core's own attachment, add one to that
index to select the roster target. After a handoff to a different peer,
keep the PTT hint and omit the roster. The index is local to its publisher.
A class alone cannot identify the channel. When direct input or a provider
reply is active, Rio rejects the fallback without interrupting either one.

When an open General conversation can admit a new utterance with interruption
kind `none`, it accepts direct TX4/`SystemAgent` input and buffered radio
fallback with `recipient_class` context. During playback, direct TX4 with a
qualified stop report follows the existing history correction and admission
sequence. Buffered fallback receives `busy` during playback or input and
cannot interrupt the current turn. Context remains local to the utterance and
conveys no Core or DCS action authority.

## Configured DCS turns

### Input completion and scope

For the [Activity defaults](../specs/interaction-model.md#activity-defaults-and-input-specific-observations)
keep the transmit route chosen at press and any already resolved spatial
referent. The [start context](../../kiki-rio/internal/voice/wire.go) carries
no roster or separate designation. The model interprets the utterance
and conversation and asks the user if the addressee remains unclear.
A filled recipient can be automatic. Never use the inference to route
or authorize a transmission.

On the connection publishing the selected Core's observations, Integration
finishes earlier writes and attempts a nonblocking sample before sending a
valid nonempty PTT release or text submission. Send all valid changes already
acquired by Integration for that completion before the completion frame,
even within the ordinary 100 ms interval. Send any changed validity stamp
first, then the accumulated Delta. Submit every fragment of a split replacement
in order, based on the preceding submitted version. Preserve pending changes
through lock contention and resume partial writes on retry. Recheck authority
before submission. Unchanged values and proofs need no extra frames. Start
the next ordinary interval at successful Delta submission. Keep recovery
Snapshots on the resync path.

While the last Delta is waiting for the socket, a relay tick may acquire
further changes. Keep them ahead of the end. Immediately before the first
end byte is accepted by TLS, drain those coalesced changes without another
sample. Finish this final batch without collecting more rows into it.
While a split has a pending tail or the final batch drains, skip new row
and validity acquisition for the same binding. Continue checking ownership,
mission and input authority and sampling independent records. Ordinary ticks
resume observation and timer delivery once capacity returns.
A blocked write that accepted zero bytes still permits insertion. Once TLS
accepts any end bytes, never reorder the frame. A Delta or a retry does not extend the input deadline.

A change in Core's World Model can still be unavailable to Integration.
For example, a busy lock on the first sample can leave no new Delta to send.
Do not wait for freshness, issue another query, share an extra capture or
reconstruct earlier state. Independent device connections have no common
ordering guarantee. Replay text submission with a synthetic completion.

When Rio processes a nonempty PTT release or text submission, bind that input
to its Activity and copy the latest valid observations already applied in
that scope. Use Rio processing order even for delayed inputs. Do not wait
for a Delta or reconstruct a past Snapshot. Run both completion events
through each sequence below, starting with estimated power off and channel
1 candidates A and B.

| Order at Rio | First model request | Subsequent evidence |
| --- | --- | --- |
| Apply power on and B,C just before completion, then queue | Estimated on and B,C | An allowed read after power goes off returns the new estimate |
| Replay completion on the publishing connection, then apply the same changes before recognition or provider commit | Estimated off and A,B, even if the Delta has an earlier observation time | A new input on channel 1 gets estimated on and B,C |
| Complete on another device before the changes arrive | Estimated off and the device’s own radio hints, without a roster | A later input on that device gets estimated on, still without the publisher’s roster |
| Apply on, complete, apply off while queued | Estimated on and A,B | A fresh permitted read gives estimated off |

Ordinary updates never rebuild that copy or continuously revise a one-shot
answer. A later input uses the updated view. Before authorizing each
instruction write, including a tool continuation, omit any selected evidence
that has since expired, become null, disappeared or lost source continuity.
Deletion followed by reinsertion also breaks continuity. Do not refill that
turn from recovery data. A change to an unselected row has no effect.
Keep unrelated values and press hints. During resync, suspend unavailable
evidence. A row break alone does not cancel the utterance, retract audio
or rewrite a submitted request, including a Grok session update.

Use valid evidence at call time for a new read. On mission, seat
or Activity replacement, or explicit withdrawal, invalidate affected evidence
and pending output under the owning path's rules. An old turn cannot acquire
new authority or carry its results into the replacement scope. For example,
switching to an Activity with empty defaults while a turn waits supplies no
old aircraft or seat to its next input. Preserve the existing
[client revision checks](#client-provided-activity) and relay checks below.

### Current publication and flight transitions

Rio keeps the admitted routing context with the input and its corresponding
provider response. Integration publishes context from its verified Core
binding. Rio captures the selected publication before committing input to the
provider. If Core state
is unavailable, the voice turn can proceed without DCS authority. An
admitted turn with a registered DCS definition keeps its own PTT and
recipient hints and the instruction to ask when the addressee is unclear,
even before the first Snapshot or with no mission. These hints alone do
not depend on a World Model publication.

A verified mission or player change preserves the voice operation and
conversation. Rio marks the flight transition in the conversation so a pilot can refer back to
what was said in the previous flight. A current-status question uses the
current Core binding. A stream outage alone does not establish a new mission.

An instruction from the previous flight loses its authority to dispatch.
A request already sent retains its delivery outcome and is never replayed.
Rio retires obsolete cockpit readouts and their unplayed audio. Ordinary
conversation remains available during the transition.

### Verified supervised Core relay

On Windows and macOS, Integration launches its private Rio child with an
inherited lifetime pipe and one verified loopback voice connection. The
launcher and the child each verify the opposite process owns the socket.
The child negotiates shared activity and Core relay frames on that same
connection. Integration counts the child as connected after v3 media
readiness and publishes the activity definition, observations and capabilities
from its local Core.

Core retains action validation and checks the current instance and mission
binding when it accepts an invocation. Integration submits scoped Core calls
in process. The child has no Core IPC credential or separate Core connection.
A socket or launcher loss retires its publication and pending work. A replacement
attachment has a fresh provider identity and needs a new Start to select the
activity. A Start before the selection is ready returns `context_changed`.
Once the current activity is available, the user can issue a fresh Start.
The supervisor still requires Core IPC authentication to initialize
before starting the child.

Both manual and supervised DCS connections use the current Core catalog for
cockpit, navigation, captured radio history, and paged mission reference
queries. Each call uses the binding captured for the turn. Query data is an observation and supplies no
action authority. A Core-connected turn can use up to three reads
in successive responses. Each response still accepts one proposal and only
the initial response can propose an action.

Core supplies qualified observations and validates action requests. Rio
correlates each sent request to its Core trace and originating operation.
After End, request `outcomes` for the original operation ID to inspect a
retained result.

A lost response after dispatch yields an unknown result. A queued result
confirms admission to the owner's queue. The Go service keeps up to 128
in-flight and settled records in memory and expires settled records after
60 seconds. General and Training have no Core action route. Integration
continues to own local recognition and cockpit fast-path handling.

## Training

Standalone Training uses the protected
[activity owner protocol](#activity-owner-tasks-and-playback-facts). A
client without an admitted owner receives `not_ready` with the reason
`activity_owner_required` on voice Start. The native owner selects and
starts the drill before voice Start and uses the fixed Fallon lesson.
It receives playback facts for its current reservation, retains an
interrupted prompt for repetition, and applies exact completed playback once.
Owner detachment retires the old incarnation and reconnecting requires a new
Training Start. See the
[Training setup and verification](../../kiki-rio/README.md#fallon-training).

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
