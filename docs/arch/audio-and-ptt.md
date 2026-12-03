# Audio and PTT

## Overview

The audio subsystem captures pilot voice via a CPAL input stream, resamples to 24 kHz mono
PCM16, and streams to Rio over a WebSocket audio bridge. Rio
forwards audio to the xAI Grok Realtime API and streams the spoken response back as binary
PCM16 frames. A lane-based `AudioMixer` (`crates/kiki-runtime/src/audio/mixer.rs`) routes three
concurrent audio sources — Rio voice, SFX, and system samples — through a single CPAL output
stream. PTT (push-to-talk) is handled by a multi-channel `PttHandler` polled by a gilrs
joystick listener.

This note complements the canonical architecture and integration docs in [overview.md](overview.md) and [../ipc/desktop-rio-audio.md](../ipc/desktop-rio-audio.md), plus the supporting subsystem note [../../crates/kiki-runtime/audio-mixer.md](../../crates/kiki-runtime/audio-mixer.md). It keeps the implementation learnings, tuning details, and failure cases that would be too low-level for those canonical docs.

## Key Learnings

### 1. Lane-Based AudioMixer Architecture

The mixer has exactly three fixed lanes: Rio (24 kHz PCM16 with runtime resampler), SFX
(pre-resampled Ogg Opus loaded at startup), and System (pre-resampled voice samples decoded
on demand). All lanes mix through a single CPAL output stream.

- **Rio lane** (`AudioLane::Rio`): uses a dedicated `rio-audio-drain` thread that mirrors
  the capture-side drain pattern in `capture.rs`. The writer pushes resampled f32 samples
  into an unbounded `VecDeque` (no backpressure from the output device; only brief
  mutex contention with the drain thread). The drain thread reads from that `VecDeque`
  and feeds the SPSC `HeapRb` ring buffer with backpressure: it parks (via
  `park_timeout(5ms)`) when the ring buffer is full. A stalled delivery eventually
  terminates rather than waiting indefinitely. The CPAL
  callback reads from the SPSC consumer via `try_pop()` — zero mutex acquisitions on the
  hot path. `SincFixedIn<f64>` resampling is configured only when `device_rate != 24_000`;
  a bypass path avoids resampling overhead on native-24 kHz devices. Params: sinc_len 256,
  f_cutoff 0.95, Linear, oversampling 256, BlackmanHarris2. Ring buffer capacity is 48K
  samples (~1s at 48 kHz; actual duration depends on the output device rate); the drain
  thread paces delivery so a larger buffer is not needed. `log::warn` fires when the pending
  `VecDeque` exceeds ~3 seconds of device-rate samples, which surfaces a stalled output device.
- **Ownership**: Rio samples retain their owner through the resampler, pending queue,
  drain batch and ring. Retirement invalidates only the captured owners; the callback
  checks ownership before selecting each sample. A sample already selected for a device
  buffer can still sound after retirement.
- **SFX / System lanes**: pre-resampled at load time; these lanes use direct SPSC push
  (no drain thread). The CPAL callback hot-path is a pure sum+volume+clamp with no
  resampling and no mutex acquisition.
  Isolated Windows settings samples instead use a separately tagged, backpressured
  contribution in the System sum. See the
  [mixer internals](../../crates/kiki-runtime/audio-mixer.md#isolated-settings-sample-contribution)
  for its independent cancellation and callback acknowledgment.
- Volume stored per lane in `AtomicU32` using `f32::to_bits()` for lock-free reads in the
  callback.
- Final pads the open owner's leftover resampler chunk and seals its delivery.
- Mixer state is held in `Mutex<RioWriteState>` (writer side); the CPAL callback reads
  from lock-free SPSC `HeapRb` ring buffers — one per lane — with no mutex acquisition on
  the hot path.
- `set_output_device` creates a new mixer, swaps the `Arc` pointer, then drops the old
  mixer; the stable `MixerHandle` sink for `CoreRuntime` is preserved across hot device
  changes without holding any lock during the swap.
- Code: `crates/kiki-runtime/src/audio/mixer.rs`, `crates/kiki-runtime/src/audio/sfx.rs`

### 2. Audio Capture and Resampling

Audio capture uses a three-tier config negotiation: exact 24 kHz mono f32 → any channels at
24 kHz → highest max rate. A `SincFixedIn` resampler converts the device's native format to
24 kHz mono i16 inside the CPAL callback before pushing to the ring buffer.

- Constants: `TARGET_SAMPLE_RATE = 24_000`, `CHUNK_SAMPLES = 480` (20 ms at 24 kHz),
  `PREROLL_SAMPLES = 12_000` (500 ms).
- Resampling happens **in the callback** before the ring buffer push; PTT press/release
  methods return `Vec<i16>` directly with no additional processing.
- `SincFixedIn` output length for a chunk does not always equal the simple ratio; pad/truncate
  to the expected target length for deterministic tests.
- For `f32 → i16` conversion, handle ±1.0 explicitly to guarantee saturation at -32768/32767.
- Generic sample conversion requires `where f32: cpal::FromSample<T>` bound.
- `cpal::SupportedStreamConfig::sample_rate()` returns `u32` directly (not a tuple `.0`).
- Code: `crates/kiki-runtime/src/audio/capture.rs`

### 3. Audio Transport and Playback Lifecycle

Capture uses the existing binary uplink described in [Desktop-Rio Audio IPC](../ipc/desktop-rio-audio.md).
The dedicated Core-Rio media connection carries identified output operations and
bidirectional notifications; its version and ordering are described in
[Core-Rio IPC](../ipc/core-rio.md).

Each provider request owns a delivery. Provider generation completion, sender
Final submission, Core final receipt and callback-consumed drain are separate
transitions. A successful send or final receipt does not prove playback. A new
pilot interruption captures a cutoff once and retires queued prior speech through
that cutoff; repeated notification of the same interruption cannot retire a
successor. An exact incomplete abort affects only its owner. A sealed predecessor
may continue draining while a successor is generated. Samples already selected for
a device buffer before retirement may still sound; physical driver output cannot
be retracted.

Rio applies initial prebuffering inside the request-owned PCM batcher before
submitting audio Data. Begin admission remains immediate. Kiki Integration voice reads
`RIO_AUDIO_PREBUFFER_MS`: an integer from 0 to 2000, default 500 ms. Invalid explicit
values fail startup; 0 selects the immediate-batching baseline. This is an
experimental starting threshold, not a claim that intermittent cutouts are fixed.

The batcher starts one deadline when the first valid PCM arrives. It releases when
the buffered audio reaches the threshold, the same duration elapses on the local
clock, or a trustworthy audio-final arrives. Timer execution can be delayed by the
Node event loop. Short completed replies therefore release before the threshold;
zero-PCM completion still sends Final(0). After startup, normal 20 ms batching resumes
without rebuffering. Initial holding adds latency and cannot compensate for every
later gap or a provider that remains slower than playback.

Held PCM uses at most 96,000 bytes per request plus the existing sub-frame remainder.
Interruption, incomplete generation and replacement discard only that request's held
PCM and timer. A delayed timer checks its captured request before releasing. The
existing connection and request fences still reject tails after reconnect. No
buffering work is added to the real-time device callback.

`PCM startup diagnostics` logs request-token timing/count metadata at release and
generation terminal: first PCM arrival, first local sink submission, held duration,
buffered audio duration, maximum input-arrival gap and source/submitted sample counts.
Submission is neither Core receipt nor playback. Valid zero-valued PCM represents
silence that can be played; it is not missing audio. Core starvation counters remain
approximate lifetime observations and do not include PCM intentionally held in Rio.
Compare identical arrival traces with buffering disabled/enabled, measuring added
startup delay separately from modeled reservoir starvation. Offline modeled
improvement does not establish audible smoothness; live results must be reported
separately. Provider final, Core receipt and drain keep their existing meanings.

The playback data callback performs bounded owner checks without Kiki locks,
allocation, logging, networking or waits. Native output faults use a separate
bounded publication path; the narrow overflow exception is described in the
[mixer implementation](../../crates/kiki-runtime/audio-mixer.md).

### 4. xAI Audio Pipeline and PTT Lifecycle

The PTT press-hold-release cycle drives the xAI buffer lifecycle:

1. **First chunk** (`!pttActive && !isLast`): call `updateChannelContext(channel)` exactly once
   per press (deduplication via `pttActive` flag).
2. **Every chunk**: call `sendAudio()` to append to xAI input buffer.
3. **Final chunk** (`isLast === true`): call `commitAndRespond()` which sends
   `input_audio_buffer.commit` then `response.create` in order.
4. Reset `pttActive = false` on release to enable the next press.

- `input_audio_buffer.clear` is **not supported** by the xAI Realtime API — sending it causes
  WebSocket disconnection. Do not call it.
- xAI does not support `response.cancel` either. When a new PTT press arrives during an active
  response, queue the commit and flush it on `response.done`.
- `response.output_audio_transcript.done` fires even for text-only mode; `event.text` can be
  `undefined` in that case.
- Delta events (`response.output_audio_transcript.delta`) are incremental fragments, not
  cumulative — accumulate until `.done`.
- xAI-native session config: `audio.input.format: {type: "audio/pcm", rate: 24000}`,
  `turn_detection: {type: null}` (disables VAD for PTT mode). Voice: `"Sal"`.
- Historical TypeScript adapter: `rio/src/realtime/xai-realtime.ts`. See the [Go Rio voice protocol](../ipc/rio-voice-v3.md) for current behavior.

### 5. Writer-Actor Pattern for BridgeClient

The original `BridgeClient` held `Arc<TokioMutex<WebSocketStream>>`, causing the PTT event
loop to hold the Mutex across async WS operations — a deadlock risk. The fix uses a persistent
writer actor:

- `BridgeClient` fields become channel-driven: `control_tx`, `audio_tx`, `writer_handle`,
  `session_counter`.
- The writer loop uses `tokio::select! { biased; }` — control channel (`FinalFrame`) has
  priority over the audio channel.
- Session-based stale-frame filtering: chunks with a `session_id` that does not match the
  active session are discarded.
- WS operations are wrapped with timeouts: 10s for connect, 5s per `send()`. Timeout/send
  failures close the WS and terminate the writer task (lazy reconnect on next press).
  The xAI Realtime WebSocket uses automatic exponential backoff reconnection (3 s base,
  1.5× multiplier, 30 s cap) with pilot-facing synthetic transcript feedback.
- `stop_audio_streaming()` is now synchronous and lock-safe: `control_tx.try_send(FinalFrame)`,
  no `.await`, no direct WS I/O.
- PTT press flow: call `audio_capture.on_ptt_press()` before any world-model lock; update
  `active_tx` via watch channel (no world-model write lock in the handler).
- Stale-event coalescing: drain the PTT event queue with `try_recv()` (last-wins) before
  processing one final event.
- Code: `crates/kiki-runtime/src/bridge/stream.rs`, `crates/kiki-runtime/src/wiring.rs`

### 6. PttHandler: Multi-Channel and Race Conditions

`PttHandler` manages four TX slots: `TX1`, `TX2`, `TX3`, `TX4`.
Bindings are stored as `HashMap<PttTxSlot, PttBindingConfig>` with a first-press-wins policy.

- **Consolidated state**: all mutable fields live in a single `PttInnerState` behind one
  `Arc<Mutex<PttInnerState>>`, eliminating torn reads from multiple independent locks.
- **Drop-before-send**: always drop the state lock guard before calling `try_send()` on
  channels to prevent holding the lock during potentially blocking operations.
- **Drain-before-listen**: `start_listening()` drains `captured_binding_rx` with `try_recv()`
  before setting the listening channel, preventing stale bindings from previous sessions.
- **Self-describing CapturedBinding**: the captured result carries its own `channel` field.
  Never rely on polling shared state to reconstruct context that was already cleared by the
  backend — the frontend guard `if (captured && ptt.listening_channel)` is a race; use
  `captured.channel` instead.
- **Polling fix**: always call `poll_captured_binding()` on every tick; apply the result only
  when `captured.channel` is present (not gated on `is_listening`).
- gilrs (`joystick.rs`): `Gilrs::new()` succeeds on Windows without connected gamepads; uses
  a 4 ms sleep in the poll loop. Disconnect events trigger `release_all()`.
- UUID from `gamepad.uuid()` is a `[u8; 16]` formatted manually as hyphenated hex.
- Code: `crates/kiki-runtime/src/ptt/handler.rs`, `crates/kiki-runtime/src/ptt/joystick.rs`,
  `crates/kiki-runtime/src/ptt/channel.rs`, `crates/kiki-runtime/src/ptt/event_loop.rs`

### 7. Transcript Handling

Transcripts flow: Rio → Core WS (`TranscriptEvent` broadcast channel) → Tauri
`app_handle.emit("transcript-event", payload)` → React state.

- **Dedup algorithm** (update-in-place): for each incoming event, search backwards for the
  last non-final entry with the same speaker. If found, replace (concatenate delta) or mark
  final. If not found, append.
- Delta events are incremental fragments — accumulate until `is_final = true`.
- `Date.now()` for React keys causes collisions when events arrive within the same millisecond;
  use a monotonic counter instead.
- `LogMessage` should be extracted to `lib/transcript-dedup.ts` for pure-function testing
  without React/DOM.
- IPC field names must be snake_case (`is_final`, `sample_rate`, `trace_id`) to match Rust
  `#[serde(rename_all = "snake_case")]`. TypeScript internal variable names stay camelCase.
- Silent message drops occur when using `if let Ok(envelope)` instead of `match` — always log
  deserialization errors with a truncated raw payload (200 chars) for debuggability.
- Code: `desktop/src/lib/transcript-dedup.ts`, `desktop/src/App.tsx`,
  `crates/kiki-runtime/src/runtime/ws_inbound.rs` and `crates/kiki-desktop/src/wiring.rs`

### 8. Audio Buffer and Playback Resampling

The playback path resamples 24 kHz audio to the device's native rate using `SincFixedIn` in
480-sample chunks with a leftover buffer for partial chunks. Resampling is performed on the
writer side (before the intermediate `VecDeque` push), not inside the CPAL callback.

- The open owner retains its resampler remainder. Final pads and seals that owner;
  exact abort discards only its remainder and invalidates its queued samples.
- Base64 PCM16 decoding: decode to bytes, parse `i16` via `from_le_bytes` per 2-byte chunk,
  convert to f32 as `sample as f32 / 32768.0`.
- Rio lane: resampled f32 samples land in an unbounded `VecDeque`; the `rio-audio-drain`
  thread feeds them into the SPSC `HeapRb`. SFX/System lanes push directly to their SPSC
  ring buffers with no intermediate queue.
- Each lane's SPSC ring buffer uses `HeapRb` split into producer/consumer; the CPAL callback
  uses `try_pop()` on each lane's consumer with zero mutex acquisitions, filling silence (0.0)
  on underrun.
- Code: `crates/kiki-runtime/src/audio/` (`playback.rs` replacement lives in `mixer.rs`)

## Common Pitfalls

1. **`input_audio_buffer.clear` crashes xAI** — this event is not in the xAI Realtime API.
  Sending it disconnects the WebSocket.

2. **Binary frame handler order** — `Message::Binary` must appear before `_ => {}` in the
   Rust WS match arms. The catch-all silently discards binary frames otherwise.

3. **camelCase vs snake_case IPC fields** — Rust serde uses `rename_all = "snake_case"`.
   TypeScript JSON payloads must use `is_final`, `sample_rate`, `trace_id`. TypeScript
   internal variable names can stay camelCase. Mismatch causes silent deserialization failure.

4. **Mutex held across async WS send** — the pre-refactor pattern of locking `BridgeClient`
   and then awaiting a WS send inside the lock deadlocks under concurrent PTT presses. Use the
   writer-actor pattern instead.

5. **PTT binding capture race** — gating `poll_captured_binding()` behind `is_listening` loses
   bindings captured in the microseconds between button press and state clear. Always poll
   unconditionally; use the self-describing `CapturedBinding.channel` as the application guard.

6. **Double `response.create`** — xAI only supports one response at a time on the default
   conversation. Queue `commitAndRespond()` when `isResponding` is true; flush on
   `response.done`. Do not gate on `response.cancel` (not supported).

7. **Trait propagation for AudioPlaybackSink** — changing the trait signature in `runtime.rs`
   requires atomic updates to all three files: `runtime.rs` (trait def), `main.rs`
   (PlaybackHandle wrapper), and the implementation file. Partial updates break compilation.

## Related Docs

- [Audio Mixer Design](../../crates/kiki-runtime/audio-mixer.md)
- [Desktop-Rio Audio IPC](../ipc/desktop-rio-audio.md)
- [Architecture Overview](overview.md)


## Voice Response Deadlines and Playback Diagnostics

The legacy Grok path gives each submitted response 30 seconds to produce its
first meaningful progress, then a 30-second inactivity window. Valid audio,
nonempty output transcript deltas, and new well-formed tool calls renew that
window only when bound to the current provider response ID. Duplicate creation,
retired/mismatched IDs, empty or malformed payloads, and session/input events do
not renew it. Responses without usable IDs retain the first-progress deadline.
A separate five-minute lifetime cap bounds continuous trickling. These are
chosen recovery limits; they are not measured network jitter thresholds.

Interruption retains output suppression and gets its own nonrenewable 30-second
retirement deadline, bounded by the original lifetime. Suppressed late traffic
and repeated interrupts cannot extend cancellation. Queued turns and tool
continuations start fresh deadlines only when their response is submitted.

`Voice response diagnostics` logs metadata every five seconds and once on each
terminal path, including timeout, reset, and disconnect. Fields identify the
local request sequence, connection generation and provider response ID, response
age, separate last-audio and last-progress ages, PCM byte/duration/chunk totals,
maximum audio callback gap, ignored progress attempts reaching the tracker, and
termination reason. Events rejected by outer response/cancellation filters are
excluded from that ignored-attempt count. Audio timing
uses a monotonic clock; text timing is not a substitute for PCM delivery timing.
No PCM payload, transcript text, tool arguments, or credentials are included in
these diagnostic records.

`Audio delivery diagnostics (coordinator lifetime)` records cumulative sent
frames/bytes, unavailable-socket frames, asynchronous/synchronous send errors,
and maximum observed WebSocket queued bytes. A successful send is transport
submission, not proof of playback. Records are rate-limited to five seconds;
final frames also produce a summary. They do not require a provider audio-final
to expose intermediate transport loss.

Core's `[playback-diagnostics]` records the selected output device, rate,
channels and buffer configuration. Periodic five-second summaries run on the
drain thread, with additional sender-final, flush and drain-stop summaries.
Counters cover input/output sample totals, write/resample duration and writer
mutex wait, device callback cadence, consumed samples, empty pops, and shared
pending, drain-local and ring occupancy. Queue snapshots are approximate and
can span concurrent transfers. Counts are lifetime totals per mixer instance;
the owned transport identifies deliveries separately from these lifetime counters.

`empty_samples` includes normal idle silence. `open_delivery_empty_samples`
counts empty pops after PCM begins and before a sender final or flush closes the
window; it is a diagnostic heuristic, not a confirmed active-response underrun
count. A missing final leaves that window open, including subsequent idle time;
use `final_received`, `open_delivery` and `last_write_age_us` with the provider's
terminal reason when interpreting it. Zero-valued PCM counts as consumed audio.
The callback only aggregates counters and publishes atomics once per callback;
it performs no diagnostic logging, allocation or locking.

These observations distinguish slow provider delivery, local transport loss,
writer/drain scheduling, backlog and callback/device stalls. They do not establish
physical audibility downstream of a virtual output device. This instrumentation
does not introduce prebuffering or change cancellation, resampling, queue limits
or queue limits.


## xAI Configured Session Readiness

The Grok adapter selects its model using the WebSocket URL query parameter,
with `grok-voice-3.0` pinned by default. Blank values and the previous
`grok-2-realtime` default migrate to that pin; explicit other model identifiers
are preserved. Model identifiers cannot contain URL query syntax. An explicit
`grok-voice-latest` selection accepts a resolved versioned voice-model ID.

Opening the socket leaves the provider connecting. Only a current-generation
`session.updated` matching the requested model, reasoning effort, instructions,
24 kHz PCM input/output, JSON transport when echoed, manual turn mode and
function-tool names resolves connection readiness. xAI can normalize tool names
into nested function objects. Manual turn acknowledgments accept `null`, an empty
object, a null/absent type, or `type: "client_controlled"`. The latter is an observed
provider acknowledgment of the manual request; its interpretation follows the
provider's manual commit contract, rather than an explicitly documented enum.
Extra threshold, silence and padding fields do not select automatic mode. When
turn detection is also echoed under `audio.input`, it must likewise be manual.
Automatic modes such as `server_vad`, unknown types and malformed values fail
verification. The request continues to use a null manual type.
Voice is requested but cannot be
verified from the current update acknowledgment, which does not echo it; tool
parameter schemas are not compared by this check.

A missing configuration acknowledgment times out ten seconds after socket open,
closes that connection and uses the existing reconnect backoff. A mismatched
acknowledgment is a fatal configuration error requiring explicit replacement.
Disconnect, close, provider error and replacement settle pending setup; retired
socket events cannot make a newer generation ready. Input and response submissions
are ignored while setup is incomplete. Later context-only updates do not restart
initial readiness or its deadline.

Each failed pending setup emits one `Session setup failed` structured record with
a local `setupAttemptId`, failure category and elapsed milliseconds. The attempt
ID also appears in the socket-open log (or handshake rejection). Configuration
mismatches identify fixed field paths: known safe enum values are included, while
unknown strings/objects are summarized by type/length. Missing and malformed fields
remain distinguishable. Instructions use equality, lengths and SHA-256 hashes;
tool differences use counts. Credentials, prompt content, audio, transcripts and
full session payloads are excluded. Other failure categories do not invent field
mismatches; cancellation/replacement settle their own attempt, and stale socket
events cannot diagnose a newer attempt. Diagnostics preserve readiness, failure
classification, deadlines and retries.

A configuration-only provider check sends `session.update`, verifies its
acknowledgment and closes without submitting audio/text or requesting a response.
It establishes session setup only, not audible playback or end-to-end voice
readiness.

The persisted `xai.reasoning_effort` setting (registry key
`xai.reasoning-effort`) accepts `high` and `none`. Existing settings default to
`high`, preserving prior provider behavior; both choices are sent explicitly.
Changes take effect when Rio restarts. Synthetic tests found delivery gaps in
both modes, so this configuration change is not a playback continuity guarantee.
The current contract is described in the [xAI speech-to-speech reference](https://docs.x.ai/developers/model-capabilities/audio/speech-to-speech).
