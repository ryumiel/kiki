# Desktop -> Rio Audio Streaming

## Purpose

macOS Integration uses the [Rio v3 voice protocol](rio-voice-v3.md) for its
supervisor-verified connection. The legacy WebSocket protocol below serves
the [remaining TypeScript deployments](../arch/rio-boundary.md#deployment-and-resource-matrix).

On the legacy route, Kiki Desktop streams PTT-gated audio from the pilot's microphone to Rio for voice recognition. Each steady-state PTT session begins with a `ptt_start` JSON frame that carries channel context (radio, frequency, recipient) sourced from the `WorldModel`; subsequent binary audio frames reuse that session context on the Rio side.

The same audio WebSocket is also used by the runtime fallback sender when local Vosk recognition
fails or is unavailable. That fallback path sends metadata first, then the same binary
`audio_capture` frames used by the steady-state PTT stream.

This is a **separate WebSocket pathway** from the Core-Rio IPC (port 7200). Kiki Desktop connects directly to Rio's audio server.

## Contract(s)

- **PTT Start**: `contracts/ptt-start.schema.json`
- **Audio Capture**: Binary frame layout (no JSON schema, see [Message Format](#message-format))
- **Fallback Audio Metadata**: `contracts/fallback-audio.schema.json`
- **Wire Contract Fixtures**: `contracts/fixtures/` — shared binary `.bin` fixtures + `manifest.json` consumed by both Rust and TS test suites to verify byte-for-byte codec agreement (see `contracts/fixtures/README.md`)

## Transport

| Parameter | Value |
|-----------|-------|
| Protocol | WebSocket (JSON + Binary) |
| Endpoint | `ws://localhost:8080/audio` |
| Runtime fallback endpoint | `ws://127.0.0.1:8080/` |
| Direction | Desktop -> Rio |
| Trigger | PTT joystick button press, plus fallback handoff on local-recognition miss |

The fallback URL includes an explicit `/` before the authentication query.
Omitting it can produce an invalid WebSocket HTTP request target when the token
is appended. Rio accepts both the root and `/audio` paths.

The Rust request-line regression runs in the normal suite. To additionally test
the production sender against Rio's authenticated audio server on an ephemeral
port, run `npm ci --prefix rio`, then
`cargo test -p kiki-runtime --lib fallback_authenticated_sender_reaches_real_rio_transport -- --ignored`.
This explicit integration test checks metadata, PCM bytes, and the final sentinel
without connecting to a cloud provider; it requires Node and Rio dependencies.

## Message Format

Audio streaming uses a hybrid protocol: an initial JSON message for context, followed by raw binary frames for audio data.

### 1. PTT Start (JSON)

Sent as a text frame once per PTT press to establish context.

```json
{
  "type": "ptt_start",
  "session_id": 42,
  "ptt_start_ms": 1741460000123,
  "ptt_channel": {
    "channel": "TX1",
    "radio_name": "UHF",
    "frequency_mhz": 265.0,
    "recipient": "Texaco",
    "recipient_type": "Radio",
    "recipient_category": "Tanker"
  }
}
```

The live writer actor also includes a monotonic per-process `session_id` for stale-frame rejection
and latency correlation. This ID comes from `BridgeClient::session_counter`, so it is stable within
the running process but is not a cross-restart UUID.

### 2. Audio Capture (Binary)

All subsequent audio chunks (including pre-roll) are sent as binary frames.

| Offset | Size | Field       | Type | Description |
|--------|------|-------------|------|-------------|
| 0      | 1    | msg_type    | u8   | `0x02` = audio_capture |
| 1      | 4    | sample_rate | u32  | Audio sample rate in Hz (always `24000`), little-endian |
| 5      | 1    | flags       | u8   | bit 0: `is_final`, bits 1-7: reserved (0) |
| 6      | N    | payload     | [u8] | Raw PCM16 little-endian mono samples |

- **is_final**: Bit 0 of the flags byte. When set to `1` (on PTT release), it signals the end of the transmission.

### 3. Fallback Audio Metadata (JSON, fallback path only)

When local Vosk recognition fails or is unavailable, `RioAudioSender` opens the same audio
WebSocket and sends a `fallback_audio` metadata frame before the binary audio frames.

```json
{
  "type": "fallback_audio",
  "session_id": "550e8400-e29b-41d4-a716-446655440000",
  "recipient_class": "Tanker"
}
```

Rio uses this metadata to synthesize a fallback channel context with `is_fallback: true`
before processing the following `audio_capture` frames.

Unlike the steady-state PTT writer path, this fallback `session_id` comes from the speech-layer
`FallbackContext` and is a session UUID rather than the bridge actor's monotonic counter.

### PttChannelContext

The `PttChannelContext` is constructed by the desktop app by querying the `WorldModel`. While the fields remain compatible with the previous VAICOM-direct implementation, the `WorldModel` now serves as the authoritative source, integrating both cockpit telemetry and communication state.

| Field | Type | Description |
|-------|------|-------------|
| `channel` | `PttTxSlot` | Enum: `TX1`, `TX2`, `TX3`, `TX4` |
| `radio_name` | `string?` | Radio label resolved from the active slot (for example, "UHF" or "ICS") — null for `SystemAgent` |
| `frequency_mhz` | `f64?` | Tuned frequency in MHz when the slot resolves through a radio context — null for `SystemAgent` |
| `recipient` | `string?` | Resolved recipient (for example, "Texaco", "Jester", or "Kiki") — null if unknown |
| `recipient_category` | `string?` | Resolved category (for example, `Tanker`, `ATC`, `System`) — null if unknown |
| `recipient_type` | `RecipientType` | Enum: `Radio`, `Ics`, `SystemAgent` |

Current resolution behavior in the press path:

- `TX1` and `TX2` resolve through radio indices `0` and `1` and emit `recipient_type: Radio`.
- `TX3` resolves through radio index `2`. It emits `recipient_type: Ics` when the resolved `RadioContext` is marked intercom; otherwise it emits `Radio`.
- `TX4` resolves as `SystemAgent`; the press path synthesizes recipient `Kiki` / category `System` but does not do radio-frequency lookup.

## Sequences

### PTT Press -> Audio Stream

```
Joystick ──button press──► PttHandler ──PttEvent::Pressed(slot)──► PTT Event Loop
                                                                         │
                                                                    resolve channel
                                                                    context (WorldModel)
                                                                         │
                                                                    has_listener()?
                                                                    ┌────┴────┐
                                                                   YES       NO
                                                                    │         │
                                                               start stream   emit overlay
                                                               via BridgeClient  "No listener"
                                                                    │
                                                               ┌─────────────┐
                                                               │  ptt_start  │──JSON WS──► Rio
                                                               │   (JSON)    │             (port 8080)
                                                               └──────┬──────┘
                                                                       │
                                                                ┌──────┴──────┐
                                                                │ audio_frame │──Binary───► Rio
                                                                │  (Binary)   │             (port 8080)
                                                                └─────────────┘
```

The `WorldModel` serves as the single source of truth for channel context. When a PTT button is pressed, the system updates the `active_tx` state in the `WorldModel`, which then resolves the appropriate frequency and recipient based on the current cockpit state (DCS-BIOS) and communication library (VAICOM).

### Channel-Aware AI Prompting

Rio uses `PttChannelContext` to build a system prompt for the AI:

| Channel Type | AI Behavior |
|-------------|-------------|
| `Radio` (with recipient) | Respond as the addressed station (e.g., Texaco tanker) |
| `Ics` | Internal crew communication, casual tone |
| `SystemAgent` | Direct interaction with the Kiki assistant |
| `fallback_audio` metadata | Cloud-recovery path keyed by recipient class after a local-recognition miss |

## Invariants

- **No-Listener Gating**: If `has_listener()` returns false for the resolved channel, audio is NOT streamed. An overlay notification is shown instead.
- **Lazy Connection**: The desktop app attempts connection to Rio's audio server on first PTT press if not already connected.
- **Token Authentication**: When Rio runs with an IPC token, the desktop client appends it as the `token` query parameter on the upgrade URL (`kiki_core::ipc_token::append_token_query`); Rio's audio server validates the token in its connection handler after upgrade and closes an unauthorized socket with code 1008 (`rio/src/transport/audio-ws.ts`).
- **First-Press-Wins**: Only one PTT channel can be active at a time. If a button is already held, subsequent presses are ignored.
- **Pre-roll**: Audio capture runs continuously with a 500ms ring buffer. On PTT press, the buffer is drained as the first audio chunk to avoid clipping the first syllable.
- **Single Writer**: Only one task sends frames to the WS. No shared mutex on the socket.
- **Non-blocking Stop**: PTT release handler never blocks on WS operations (uses `try_send` on control channel).

## Windows playback checkpoint qualification

The legacy PCM mixer can estimate a conservative played prefix for a terminal,
not exact playback completion. The [terminal playback checkpoint contract](core-rio.md#terminal-playback-checkpoint)
owns its applicability and wire semantics. The mixer tracks real source audio
through resampling and places sparse owner-tagged markers behind the corresponding
samples. It excludes padding, underrun and other lanes from source credit. At the
end of the batch containing a marker, its eligibility deadline is the full batch
duration plus one additional duration of that same batch. Only a later healthy
callback can publish it. This fixed margin is not fitted to a profile; callback
progress alone cannot prove what reached a listener.

Shipped builds currently have no qualified Windows endpoint profiles. A missing
or unmatched profile therefore yields unknown playback. Observed Rio lane mute,
stream error, callback stall, or route or configuration change also invalidates
the estimate. Rio uses fresh-conversation recovery when playback is unknown.
The macOS device timing path does not enable these markers.

Qualify only the exact candidate and endpoint configuration that will use the
estimate. Keep the estimate disabled if a probe is unavailable, inconclusive,
or fails. Repeat qualification after a timing or configuration change; one
passing setup does not qualify other devices or profiles. Use a diagnostic
candidate without changing the operator's routing or PTT configuration:

1. Record the candidate identity, Kiki's actual WASAPI render endpoint, the
   downstream recording point and the complete input/output route. Record sample
   rate, channel count, callback frame size or observed range, maximum healthy
   callback gap, and the marking-batch duration and equal additional margin.
   Capture identifiable speech, including a suitable synthetic stimulus, at a
   matched Windows loopback or equivalent tap representing the qualified output
   point. Verify that the candidate's audio reaches it. Record alignment method
   and uncertainty, and bound any downstream gap where the route includes one
   before judging lead or lag. A particular headset or in-person listener is not
   required.
2. Interrupt identifiable speech during playback and just after mixer drain.
   Compare each frozen source checkpoint to the recording, accounting for that
   bound and alignment uncertainty. Record worst observed lead and lag and the
   repeated fragment. Both windows require zero observed lead and at most one
   short repeated word; otherwise leave the estimate disabled.
3. On the same setup, observe a real partial interruption, the exact matching
   provider truncation acknowledgement and exactly one submission of the
   interrupting utterance in the same conversation. Force a stall or route loss
   and verify unknown playback and fresh-session recovery. Keep acceptance open
   if any observation fails or cannot be made.

A BlackShark preflight observed the Voicemeeter main strip routed to A1 and the
BlackShark output at 48 kHz; a read-only A1 monitor initialized at 48 kHz stereo.
Direct shared WASAPI render loopback on that endpoint returned device-in-use.
The preflight did not observe candidate signal, audible downstream delay, or
interruption timing and continuation. It is not qualification evidence. A fresh
matched-route capture and the observations above are still needed.

## Conversation control boundary

Rio now forwards accepted PCM through the optional media surface of its selected provider
adapter. `ConversationSession` owns first-press/release handling, a bounded held-PTT deadline,
and interruption requests; the provider adapter owns wire response creation and cancellation.
On this legacy route, Integration voice retains the fallback/SystemAgent routing.
Channel metadata remains bound to the PTT session. Rio captures the latest
synchronized cockpit baseline at nonempty release, then installs the captured
instructions before provider input commit and response creation. A long hold
therefore uses release-time cockpit context. Queued turns retain their own
captured instructions; older continuations are unchanged. Fallback recipient
class alone supplies no station or radio identity. The
[interaction model](../specs/interaction-model.md#compact-cockpit-baseline)
owns baseline content, bounds and source qualification.
The [deployment matrix](../arch/rio-boundary.md#deployment-and-resource-matrix)
describes the local-runtime consumers of this protocol. Kiki Frontend voice
allocates no listener/output for it or Core audio socket. JSON chunk encoding is
retained alongside binary audio.

The accepted native-client direction puts microphone, playback and client transport
in Kiki's Rust desktop client layer, presentation in its Tauri frontend, and the
provider connection inside Rio. Desktop client mode must work without a local
Core/runtime bootstrap; the existing local-runtime desktop composition remains. The [local native-client boundary](native-client.md) has its own implemented v2
contract; it does not extend this legacy PCM protocol. The offline simulation CLI carries no audio. See
[Rio architecture](../../rio/architecture.md) for current seams and transition gaps, and
[native-client behavior](../specs/native-client-voice-session.md) for intended lifecycle
semantics. Cancelling speech does not imply cancellation or undo of a Core command.

## Related

- [Core-Rio IPC](core-rio.md) — Tool execution and telemetry (port 7200)
- [Desktop frontend README](../../desktop/README.md) — desktop app entry point, runbook links, and troubleshooting pointers

## Concurrency Model

The Context Bridge uses a persistent writer actor pattern to eliminate deadlocks:

- **Single Writer Task**: Owns the WebSocket write half exclusively (no shared mutex)
- **Control Channel**: `mpsc::Receiver<WriterControl>` for Start/FinalFrame commands (buffer: 4)
- **Audio Channel**: `mpsc::Receiver<AudioChunk>` for audio frames (buffer: 32)
- **Priority Selection**: `tokio::select! { biased; }` ensures control messages process before audio backlog
- **Session-Based Routing**: Monotonic session IDs ensure stale chunks from previous PTT presses are discarded
- **Timeout Guards**: 5s per WS send, 10s for connection handshake

The fallback sender is separate from that persistent writer actor. It is a fire-and-forget path:
connect, send `fallback_audio`, send binary frames, send final sentinel, disconnect.

The deadlock this replaces was a shared WebSocket mutex held across `send().await`
while the sequential PTT loop also needed the same socket to flush the final
frame. Moving socket ownership into the writer actor removes that lock-sharing
pattern entirely.

Additional implementation invariants:

- `ActiveTx` updates use a watch channel rather than a world-model write lock,
  so the PTT loop does not block on state publication.
- PTT press ordering prioritizes audio capture and preroll before slower context
  resolution, reducing first-syllable clipping.
- Session IDs are attached to `Start`, `Chunk`, and `FinalFrame` commands so
  late audio from an old press is dropped instead of bleeding into a new
  session.

## Correlation and Latency Signals

The steady-state bridge path carries a two-part session key across the
boundary:

- `session_id` for monotonic per-press identity
- `ptt_start_ms` for wall-clock correlation from the original press event

The fallback sender only preserves `session_id`. Because `fallback_audio`
metadata does not carry `ptt_start_ms`, `rio` synthesizes the fallback session
timestamp from local receipt time.

Operationally useful log boundaries:

- PTT start receipt at the Rio boundary
- first audio arrival for a session
- final transcript completion
- PTT end and total bytes sent
- response completion from the Rio side

These are the lowest-rot places to debug end-to-end audio latency without
instrumenting every individual chunk send.

## Failure Modes

| Failure | Detection | Recovery |
|---------|-----------|----------|
| WS connection lost during streaming | Timeout on `ws.send()` (5s) | Writer exits, bridge marks disconnected, next PTT press reconnects |
| Rio backpressure (slow consumer) | Timeout fires, WS closed | Clean reconnect on next press |
| Rapid PTT toggle (stale chunks) | Session ID mismatch | Writer discards chunks not matching current session |
| Bridge writer task death | `writer_handle.is_finished()` check | Bridge clears senders + streaming flag, lazy-reconnect on next press |

All failures result in clean state: bridge marks itself disconnected, streaming flag cleared, next PTT press triggers reconnection.
