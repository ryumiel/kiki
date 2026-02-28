
# Audio Pipeline Hardening Plan

> **Source:** [Intent Recognition & Audio Pipeline — Final Review](../design/intent-audio-pipeline-review.md), §6 Action Items
> **Created:** 2026-02-28
> **Last reviewed:** 2026-03-01 (architect + critic, R2)

---

## Goals

Address the 8 prioritized action items from the pipeline review. Fix two
confirmed production bugs (abort panic, silent audio failure), extract an
`AudioSource` trait to unblock integration testing, add tests for the
untested PTT event loop, and apply targeted housekeeping (test extraction,
documentation, prefix extraction, VAD parameterization).

---

## Phase 1 — Bugfixes (independently shippable)

*Fix confirmed production bugs. No refactoring dependency — ship immediately.*

### 1.1 Handle `AudioCapture::start()` failure in event_loop.rs

**Source:** [Review §5.2, Item #4](../design/intent-audio-pipeline-review.md#52-error-recovery-gaps)

In [event_loop.rs L148–164](../../src/ui-desktop/ptt/event_loop.rs#L148-L164),
when `ctx.audio_capture.start(None)` returns `Err`, the function logs a warning
and **falls through** — starting a dead session with no audio. The user gets no
feedback; the session times out with garbage results.

**Steps:**

1. After the `Err` branch in `handle_ptt_pressed()`, emit a UX event with
   `kind: "audio_capture_failed"` containing the error message. Follow the
   existing `emit_ux_event()` fire-and-forget pattern (see
   [ux_events.rs](../../src/ui-desktop/ux_events.rs)).
2. Add the `audio_capture_failed` kind to the `UxEvent` discriminated union
   in [contracts/ui-event-ux.schema.json](../../contracts/ui-event-ux.schema.json)
   and [launcher/src/types/ux-events.ts](../../launcher/src/types/ux-events.ts).
3. `return` early from `handle_ptt_pressed()` after emitting the error event.
4. **Guard the release path:** In `handle_ptt_released()`, check whether a
   session was actually started by testing `ptt_session_state.is_some()`
   (set during `PttPressOutcome::SessionStarted`). If no session exists,
   skip `speech_handle.release()` and dispatch — just log and return. This
   prevents calling release on a session that never started.

   **Note on `stop_capture()` placement:** `stop_capture()` on an idle
   `BridgeClient` (no prior `start_capture()`) is benign — `producer_handle`
   is `None` and `on_ptt_release()` drains an empty accumulator. The guard
   should be placed **after** `stop_capture()` but **before**
   `speech_handle.release()` to avoid unnecessary release/dispatch calls
   while still cleaning up any bridge state.

**Verification:**

- Automated test (deferred to Phase 3, Step 3.4) using `MockAudioSource` that
  returns `Err` from `start()`. Assert: UX event emitted, no speech actor
  press, subsequent release is a no-op.
- Manual smoke test: unplug audio device, press PTT, confirm overlay shows
  error feedback.

**Effort:** Small (~1 hour)

---

### 1.2 Fix `BridgeClient` chunk receiver abort panic

**Source:** [Review §5.2.1](../design/intent-audio-pipeline-review.md#521-confirmed-crash-chunk-receiver-already-taken-streamrs394)

**Root cause:** `stop_capture()` at [stream.rs L472](../../src/ui-desktop/bridge/stream.rs#L472)
calls `handle.abort()` on the producer task. This kills the task before
`return_chunk_receiver(chunk_rx)` at [L427](../../src/ui-desktop/bridge/stream.rs#L427)
executes. The receiver is a take-once resource (`Mutex<Option<Receiver>>`);
once lost, the next `start_capture()` panics at [L393](../../src/ui-desktop/bridge/stream.rs#L393):
`"chunk receiver already taken"`.

**Four abort sites (all need fixing):**

| Site | Location | Current behavior |
|------|----------|-----------------|
| `stop_capture()` | [stream.rs L472–480](../../src/ui-desktop/bridge/stream.rs#L472-L480) | `handle.abort()` |
| `start_capture()` | [stream.rs L433–435](../../src/ui-desktop/bridge/stream.rs#L433-L435) | `handle.abort()` on stale producer |
| `shutdown()` | [stream.rs L510–522](../../src/ui-desktop/bridge/stream.rs#L510-L522) | `handle.abort()` on producer + writer |
| `test_recognition.rs` | [test_recognition.rs L99](../../src/ui-desktop/commands/test_recognition.rs#L99) | `.expect()` panic on lost receiver |

**Steps:**

1. **Add cancellation signal to the producer loop.** Replace the blocking
   `chunk_rx.recv().await` with `tokio::select!` between `chunk_rx.recv()`
   and a `tokio::sync::Notify` (or `watch::channel<bool>`). When the
   cancellation signal fires, the producer exits the loop and reaches
   `return_chunk_receiver()` even when no audio chunks are in flight
   (device failure, USB disconnect, silence). This is critical because
   cooperative shutdown via `streaming.store(false)` alone is insufficient —
   `recv().await` blocks indefinitely if no chunks arrive, and the short
   timeout fallback still requires abort (same bug).

2. **Change `stop_capture()` to cooperative shutdown:**
   - Set `streaming = false`
   - Fire the cancellation `Notify`
   - `await` the `JoinHandle` with a short timeout (50ms — 2.5× the 20ms
     chunk period)
   - If timeout fires (shouldn't with the `Notify`), abort as last resort

3. **Defensive fallback at `take_chunk_receiver()`:** Replace the `.expect()`
   at [L394](../../src/ui-desktop/bridge/stream.rs#L394) with graceful
   handling: if `take_chunk_receiver()` returns `None`, log a warning and
   skip spawning the audio producer for this session. The bridge audio path
   degrades gracefully (Vosk 16 kHz path is unaffected). This is the
   **load-bearing safety net** for the timeout-abort edge case.

4. **Apply the same pattern to `start_capture()` and `shutdown()`:** Both
   sites abort the producer handle — replace with cooperative shutdown
   + cancellation signal + defensive fallback.

5. **Fix `test_recognition.rs` abort path:** The spawned audio producer at
   [test_recognition.rs L97–125](../../src/ui-desktop/commands/test_recognition.rs#L97-L125)
   also calls `.expect("chunk receiver already taken")` at
   [L99](../../src/ui-desktop/commands/test_recognition.rs#L99). If the task
   is superseded (generation counter check) or panics, `chunk_rx` is dropped
   without `return_chunk_receiver()` — same receiver-loss bug. Apply the
   defensive `None` handling at minimum; cooperative shutdown via generation
   counter already provides the cancellation signal.

**16 kHz path is NOT vulnerable:** The 16 kHz receiver is taken once at
wiring time in [wiring.rs L155](../../src/ui-desktop/wiring.rs#L155) and
handed to `SpeechHandle`. It is not managed by the bridge producer and is
not affected by abort.

**Channel recovery after permanent loss:** If abort fires as last resort
and the receiver is permanently lost, `AudioCapture` has no
`recreate_chunk_channel()` mechanism — the 24 kHz bridge audio path is dead
for the rest of the application lifetime. The Vosk 16 kHz path is unaffected.
Mitigation: the defensive `None` on `take_chunk_receiver()` logs a warning
when this occurs. A full recovery mechanism (recreating the mpsc channel
pair) is out of scope for this plan but should be tracked as a follow-up if
the timeout-abort edge case is observed in production.

**Implementation note:** The `notified()` future inside the producer's
`tokio::select!` must be created/stored **before** entering the select
(e.g., `let notified = cancel.notified();` outside the loop body, or
re-created each iteration). Creating it inside `select!` risks missing a
signal sent between iterations.

**Alternative considered:** `tokio::sync::oneshot` as cancellation token
(standard Rust async cancellation pattern). Simpler than `Notify` — one
mechanism instead of `Notify` + timeout + abort. Rejected because `oneshot`
is single-use; a `Notify` can be re-armed across multiple producer spawns
without recreating the signal.

**Verification:**

- Regression test: `start_capture()` → `stop_capture()` → `start_capture()` — no panic.
- Test with blocked recv: `stop_capture()` when no audio chunks are in flight — verify `Notify` wakes producer and receiver is recovered.
- Test rapid press/release/press: verify audio flows after restart.
- Test that `take_chunk_receiver()` returning `None` degrades gracefully (no panic, warning logged).
- Test `test_recognition.rs`: `start_test_recognition()` → `stop_test_recognition()` → `start_test_recognition()` — no panic.

**Effort:** Medium (~4–5 hours)

---

## Phase 2 — Trait Extraction

*Extract `AudioSource` trait to unblock Phase 3 testing.*

### 2.1 Extract `AudioSource` trait from `AudioCapture`

**Source:** [Review §6, Item #2](../design/intent-audio-pipeline-review.md#tier-1--high-impact-address-now)

`AudioCapture` in [capture.rs](../../src/ui-desktop/audio/capture.rs) directly
creates CPAL streams, SPSC rings, and drain threads. There is no abstraction
boundary — all consumers hold `Arc<AudioCapture>`. This blocks deterministic
integration testing of the PTT pipeline.

**Trait surface (15 methods across all consumers):**

| Method | Consumer(s) | Notes |
|--------|-------------|-------|
| `start(device: Option<String>) → Result<()>` | PttEventLoop, AppState | `Box<dyn Error>` return |
| `stop()` | PttEventLoop, AppState | |
| `is_running() → bool` | PttEventLoop, test_recognition | |
| `is_active() → bool` | — | PTT state query |
| `on_ptt_press() → Vec<i16>` | PttEventLoop, test_recognition | Returns preroll |
| `on_ptt_release() → Vec<i16>` | BridgeClient, test_recognition | Returns accumulated audio |
| `drain_pending_chunks()` | PttEventLoop | |
| `take_chunk_receiver() → Option<Receiver>` | BridgeClient, test_recognition | 24 kHz path |
| `return_chunk_receiver(rx)` | BridgeClient, test_recognition | 24 kHz path |
| `take_chunk_receiver_16k() → Option<Receiver>` | wiring.rs (once) | 16 kHz path — wiring only |
| `dropped_drain_chunks() → u32` | PttEventLoop | Metrics |
| `dropped_drain_chunks_16k() → u32` | PttEventLoop | Metrics |
| `get_rms_level() → f32` | PttEventLoop, AppState | |
| `get_status() → AudioCaptureStatus` | AppState | Tauri command |
| `health_snapshot() → AudioHealthSnapshot` | AppState | Core state polling |

**Steps:**

1. Define `pub trait AudioSource: Send + Sync` in
   [src/ui-desktop/audio/mod.rs](../../src/ui-desktop/audio/mod.rs) (or a
   new `audio/source.rs`). Include all 15 methods. Use
   `Result<(), Box<dyn std::error::Error + Send + Sync>>` for `start()`.
   Match the actual signature: `start(device: Option<String>)` (not
   `Option<&str>`) per [capture.rs L366](../../src/ui-desktop/audio/capture.rs#L366).

2. Implement `AudioSource for AudioCapture`.

3. Update consumers to `Arc<dyn AudioSource>`:
   - [PttEventLoopContext](../../src/ui-desktop/ptt/event_loop.rs#L39):
     `audio_capture: Arc<dyn AudioSource>`
   - [BridgeClient](../../src/ui-desktop/bridge/stream.rs#L66):
     `audio_capture: Arc<dyn AudioSource>`
   - [test_recognition.rs](../../src/ui-desktop/commands/test_recognition.rs):
     uses `AudioCapture` at 9 call sites — update to trait methods
   - [wiring.rs](../../src/ui-desktop/wiring.rs#L164): construction site,
     passes `audio_capture.clone()` to `BridgeClient::new()` — update
     signature

   **`AppState` exclusion:** [AppState](../../src/ui-desktop/main.rs#L69)
   at [main.rs L71](../../src/ui-desktop/main.rs#L71) holds
   `pub(crate) audio_capture: Arc<AudioCapture>` and exposes it to Tauri
   commands: `start_audio_capture`, `stop_audio_capture`,
   `get_audio_capture_status`, `get_audio_input_level`
   ([audio.rs L86–106](../../src/ui-desktop/commands/audio.rs#L86-L106)),
   and `get_core_state`
   ([status.rs L55](../../src/ui-desktop/commands/status.rs#L55)).
   Keep `AppState` as concrete `Arc<AudioCapture>` — Tauri command handlers
   are **not** in the test boundary (they require `State<AppState>` which
   depends on Tauri infrastructure). The trait is only needed for
   `PttEventLoopContext`, `BridgeClient`, `test_recognition`, and `wiring`.

4. Create `MockAudioSource` in a test module:
   - Controllable `start()` success/failure
   - Provides working `mpsc::Sender`/`Receiver<Vec<i16>>` pairs from
     `take_chunk_receiver()` (not just `None` — callers depend on a real
     channel for `spawn_audio_producer`)
   - Configurable `on_ptt_press()` preroll return
   - Counter-based `dropped_drain_chunks()` / `dropped_drain_chunks_16k()`

5. Follow the existing `dyn RecognizerBackend` trait-object pattern used in
   the speech layer.

**Object safety note:** Trait must be object-safe for `Arc<dyn AudioSource>`.
All methods use `&self` — no generics, no `Self` returns. `Send + Sync`
bounds required because `AudioCapture` is shared across threads via `Arc`.

**Verification:**

- `cargo build --workspace` — all consumers compile against trait.
- `cargo test --workspace` — no regression.
- `cargo clippy --workspace` — clean.

**Effort:** Medium (~4–6 hours)

---

## Phase 3 — PttEventLoop Tests

*Add automated coverage for the most critical untested component.*

### 3.1 Abstract event emission from `AppHandle`

**Prerequisite for PttEventLoop testing.** `PttEventLoopContext` requires
`app_handle: AppHandle` ([event_loop.rs L41](../../src/ui-desktop/ptt/event_loop.rs#L41)).
`handle_ptt_pressed` calls `emit_ux_event(&ctx.app_handle, ...)` and
`overlay_bridge::emit_overlay(&ctx.app_handle, ...)`. `AppHandle` cannot be
constructed in unit tests without Tauri test infrastructure.

**Approach:** Extract a `UxEventSink` trait:
```rust
trait UxEventSink: Send + Sync {
    fn emit_ux_event(&self, channel: &str, payload: serde_json::Value);
    fn emit_overlay(&self, message: &str, duration_ms: Option<u64>);
}
```

**Object-safety note:** The current `emit_ux_event()` in
[ux_events.rs L43](../../src/ui-desktop/ux_events.rs#L43) takes
`&impl Serialize` — this is NOT object-safe for `dyn` dispatch. The trait
must accept pre-serialized `serde_json::Value` instead. Callers serialize
payloads before calling the trait method.

**`emit_recognition_ux_events` scope:** The helper at
[ux_events.rs L313](../../src/ui-desktop/ux_events.rs#L313) currently takes
`&AppHandle` directly and emits multiple UX events (partials, result, dispatch).
Refactor this function to accept `&dyn UxEventSink` instead of `&AppHandle`.
This is the heaviest callsite — all event emissions in the PTT release path
flow through it.

Implement for `AppHandle` (production) and `CollectingEventSink` (test — stores
events in `Arc<Mutex<Vec<serde_json::Value>>>` for assertion). Replace
`app_handle: AppHandle` in `PttEventLoopContext` with
`event_sink: Arc<dyn UxEventSink>`.

**Effort:** Small–Medium (~2.5 hours, increased for Serialize refactor)

### 3.2 Create test infrastructure

Create [src/ui-desktop/ptt/event_loop_tests.rs](../../src/ui-desktop/ptt/event_loop_tests.rs).

Build a `make_test_context()` constructor that wires:

| Dependency | Test implementation |
|------------|-------------------|
| `AudioCapture` | `MockAudioSource` (from Phase 2) |
| `SpeechHandle` | Real `SpeechHandle` with `MockBackend` (from existing `test_helpers.rs`) |
| `BridgeClient` | Real `BridgeClient` with `MockAudioSource` (no WS connection — bridge degrades gracefully) |
| `PttHandler` | Real `PttHandler` — provides `get_event_rx()` channel |
| `AudioMixer` | Real `AudioMixer` (in-memory, no device) |
| `SfxBank` | Real `SfxBank` (loads from test data or empty) |
| `WorldModel` | Real `WorldModel` with test radio context |
| `CoreRuntime` | Real `CoreRuntime` (in-memory) |
| `event_sink` | `CollectingEventSink` (from Step 3.1) |
| `overlay_tx` | Real `broadcast::channel` — receiver checked in assertions |
| `active_tx_tx` | Real `watch::channel` |
| `session_owner` | Real `SessionOwner` |

**Note:** 10+ dependencies, but most can use real implementations (not mocks)
because they are lightweight in-memory structs. Only `AudioCapture` and event
emission need mock/trait abstractions.

**Effort:** Medium (~3–4 hours)

### 3.3 Add test cases

**Priority test cases:**

| # | Test case | Assertion |
|---|-----------|-----------|
| 1 | PTT press → audio flows → release → dispatch | `RecognitionResult` produced, `tool_dispatched` UX event emitted, `ptt_session_begin`/`ptt_session_end` bracketing |
| 2 | PTT press when `start()` fails | Early return, `audio_capture_failed` UX event, no speech actor press |
| 3 | PTT press → timeout → auto-finalization | Session finalized after speech actor timeout. **Note:** timeout is owned by the speech actor (not event loop) — test needs either a `MockSpeechHandle` that fires timeout immediately, or a shortened timeout injected via config |
| 4 | Rapid press/release/press | Second press starts cleanly after first release completes |
| 5 | Bridge WS not connected | Vosk 16 kHz path produces result; bridge failure doesn't affect dispatch |
| 6 | `SpeechHandle.press()` returns `PttPressOutcome::Error` | Error propagated, `ptt_session_end` with error, no dispatch attempted. **Note:** `PttPressOutcome` has only 3 variants: `SessionStarted`, `UnmappedCategory`, `Error` — there is no `AlreadyActive` variant |
| 7 | `WorldModel` returns context with no frequency match | "No listener" UX feedback emitted |
| 8 | `PttDispatcher.dispatch()` returns `Blocked` | `tool_blocked` UX event with `blockedReason` |
| 9 | PTT release without prior press (session_owner guard) | Guard detects no active session, release is no-op — no panic, no dispatch, no UX event |
| 10 | TX4 (System+Agent) PTT press path | Different TX slot routes through agent path, not radio path |
| 11 | TX4 (System+Agent) PTT release path | Agent dispatch path produces correct UX events |
| 12 | Event coalescing under rapid state changes | Multiple state transitions within one `select!` iteration don't produce duplicate events |
| 13 | Recognition partials don't leak after session end | After `ptt_session_end`, no further `recognition-partial` events emitted |

**Effort:** Medium–Large (~5–7 hours, 13 test cases)

### 3.4 Automate Step 1.1 verification

Add a test using `MockAudioSource` configured to fail on `start()`:
- Assert: `audio_capture_failed` UX event emitted via `CollectingEventSink`
- Assert: no `speech_handle.press()` call
- Assert: subsequent PTT release is a no-op (no panic, no dispatch)

This replaces the "manual test" verification from Phase 1.

**Effort:** Small (~1 hour)

**Phase 3 exit criteria:**
- ≥12 test cases passing in `event_loop_tests.rs`
- `cargo test -p naval-aviation-launcher -- event_loop` green
- Phase 1.1 (audio failure) has automated coverage

---

## Phase 4 — Housekeeping (independent, parallel)

*Each task is independently shippable. No ordering dependencies.*

### 4.1 Extract orchestrator tests into `orchestrator_tests.rs`

**Source:** [Review §6, Item #5](../design/intent-audio-pipeline-review.md#tier-2--valuable-schedule-soon)

Move the `#[cfg(test)] mod tests` block (lines ~429–1514, ~1,085 lines, 33
test functions) from [orchestrator.rs](../../src/core/speech/orchestrator.rs#L429)
into a separate file.

**Primary approach:** Use
`#[cfg(test)] #[path = "orchestrator_tests.rs"] mod tests;` in
`orchestrator.rs`. This preserves `super::*` access without changing
directory structure and has the smallest git diff.

**Alternative (if full restructure preferred):** Restructure `orchestrator.rs`
into a directory: `orchestrator/mod.rs` + `orchestrator/tests.rs`. This also
preserves `super::*` access. The `OrchestratorTestExt` trait and
`make_orchestrator()` move with the tests. Update `mod.rs` (or parent module
declaration) to use `mod orchestrator;` as a directory module.

**Verification:** `cargo test -p naval-aviation-core -- orchestrator` — all 33
tests pass.

**Effort:** Small (~1 hour)

### 4.2 Document single-threaded runtime invariant

**Source:** [Review §5.6](../design/intent-audio-pipeline-review.md#56-single-threaded-runtime-invariant)

The `tokio::select!` correctness in `run_actor()` at
[actor.rs L286](../../src/core/speech/actor.rs#L286) depends on
`Builder::new_current_thread()` at [L77](../../src/core/speech/actor.rs#L77).
The invariant is documented in a code comment at
[L415–425](../../src/core/speech/actor.rs#L415-L425) but not enforced.

**Steps:**

1. Add a module-level `# Safety` doc comment on `run_actor()` explaining:
   - The function MUST run on a `current_thread` runtime
   - Multi-threaded runtime would allow concurrent `tokio::select!` arm
     execution, causing double-finalization
   - The `AtomicBool` swap is the serialization guard, but only works because
     arms are mutually exclusive
2. Add a runtime assertion at the top of `run_actor()`:
   ```rust
   debug_assert!(
       tokio::runtime::Handle::current().runtime_flavor()
           == tokio::runtime::RuntimeFlavor::CurrentThread,
       "speech actor must run on a current_thread runtime"
   );
   ```
   Note: `runtime_flavor()` is stable since tokio 1.30. Verify against the
   pinned version in `Cargo.toml`. If unavailable, use comment-only approach.
3. Reference the existing comment block at L415–425 from the new doc.

**Decision: `debug_assert!` vs `assert!`:** Use `debug_assert!` — this is a
developer-facing invariant, not a recoverable runtime error. If someone changes
the runtime in dev, the debug build catches it. In release, the overhead of the
check is unnecessary.

**Verification:** `cargo test -p naval-aviation-core -- actor` — passes.

**Effort:** Trivial (~30 min)

### 4.3 Extract prefix resolution into `prefix_resolver.rs`

**Source:** [Review §6, Item #7](../design/intent-audio-pipeline-review.md#tier-2--valuable-schedule-soon)

Extract the most edge-case-prone helpers from
[radio_session.rs](../../src/core/speech/radio_session.rs) into a new
[prefix_resolver.rs](../../src/core/speech/prefix_resolver.rs)::

| Function | Current location | Purpose |
|----------|-----------------|---------|
| `build_prefix_class_map()` | [L336–370](../../src/core/speech/radio_session.rs#L336-L370) | callsign → `RecipientClass` lookup map |
| `resolve_prefix_class()` | [L372–383](../../src/core/speech/radio_session.rs#L372-L383) | Resolve class from prefix token |
| `build_recipient_prefixes()` | [L114–175](../../src/core/speech/radio_session.rs#L114-L175) | Build parser + grammar prefix lists |
| `build_sender_prefixes()` | [L180–201](../../src/core/speech/radio_session.rs#L180-L201) | Build sender prefix lists |
| `dedupe_preserve_order()` | [L317–329](../../src/core/speech/radio_session.rs#L317-L329) | Generic dedup utility |

**Boundary note:** `resolve_prefix_class()` depends on `RecipientResolver`.
Callers in `radio_session.rs` must thread the resolver through. All functions
are currently private (`fn`, not `pub`) — promote to `pub(super)` or
`pub(crate)` in the new module.

**Verify no other callers of `dedupe_preserve_order`:** It's generic
(`T: Clone + Eq + Hash`) — confirm no usage outside `radio_session.rs` before
moving.

**New tests in `prefix_resolver.rs`:**
- Overlapping callsign prefixes (e.g., "Magic" vs "Magic 1-1")
- Empty `recipients_on_frequency`
- Case sensitivity edge cases

**Verification:** `cargo test -p naval-aviation-core -- radio_session` +
`prefix_resolver` — all pass.

**Effort:** Small (~2 hours)

### 4.4 Parameterize VAD thresholds

**Source:** [Review §5.4](../design/intent-audio-pipeline-review.md#54-vad-robustness)

`VadState` in [vad.rs](../../src/core/speech/vad.rs) has hardcoded defaults:
`ema_factor=4.0`, `hangover_chunks=3`, `alpha=0.05`, `min_threshold=100.0`.
The `with_alpha()` builder exists at [L105–109](../../src/core/speech/vad.rs#L105-L109)
but `with_min_threshold()` does **not** — `min_threshold` is unreachable from
outside the constructor.

**Steps:**

1. Create `VadConfig` struct in `vad.rs`:
   ```rust
   pub struct VadConfig {
       pub ema_factor: f64,
       pub hangover_chunks: u32,
       pub alpha: f64,
       pub min_threshold: f64,
   }
   ```
2. Implement `Default for VadConfig` returning the current magic numbers.
3. Add `VadState::from_config(config: VadConfig)` constructor.
4. Thread `VadConfig` through `ActiveSession::new()` in
   [session_state.rs](../../src/core/speech/session_state.rs#L113) — currently
   hardcodes `VadState::new(4.0, 3)`. Replace with
   `VadState::from_config(vad_config)` where `vad_config` is passed to
   `ActiveSession::new()`.
5. Keep `VadState::new()` and `with_alpha()` as convenience constructors
   (backward compatible with existing tests).

**`Deserialize` deferred:** Do NOT implement `serde::Deserialize` on `VadConfig`
yet — there is no runtime consumer (no config UI, no settings file loader). Add
it when a concrete consumer exists. Premature `Deserialize` constrains the
struct layout without a verified consumer.

**Config source (current):** `VadConfig::default()` — no runtime config UI
or file source yet. The immediate value is: (a) tests can override thresholds,
(b) future per-aircraft profiles or settings UI can inject values without code
changes, (c) `min_threshold` becomes reachable.

**Do NOT route through `SessionConfig`** — that struct at
[speech/mod.rs L130](../../src/core/speech/mod.rs#L130) holds session-start
metadata (`grammar_id`, `session_id`, `grammar_json`). `VadConfig` is a
runtime tuning parameter that belongs at orthestrator/session construction
level.

**Verification:** `cargo test -p naval-aviation-core -- vad` — all pass.

**Effort:** Small (~1.5 hours)

---

## Dependency Graph

```
Phase 1 (Bugfixes) — independently shippable, ship first
  1.1 AudioCapture::start() failure handling
  1.2 BridgeClient abort panic fix
  (no dependency between 1.1 and 1.2; 1.1 is faster, do first)

Phase 2 (Trait Extraction)
  2.1 AudioSource trait ← blocks Phase 3

Phase 3 (PttEventLoop Tests)
  3.1 UxEventSink trait (AppHandle abstraction)  ← blocks 3.2
  3.2 Test infrastructure                        ← blocks 3.3
  3.3 Test cases
  3.4 Automated Phase 1.1 verification           ← depends on 3.2

Phase 4 (Housekeeping) — all independent, parallel with any phase
  4.1 Orchestrator test extraction
  4.2 Runtime invariant documentation
  4.3 Prefix resolver extraction
  4.4 VAD config parameterization
```

---

## Estimated Timeline

| Phase | Effort (single dev) | Cumulative |
|-------|---------------------|------------|
| Phase 1 — Bugfixes | ~0.75 day | ~0.75 day |
| Phase 2 — Trait Extraction | ~1.25 days | ~2 days |
| Phase 3 — PttEventLoop Tests | ~2.25 days | ~4.25 days |
| Phase 4 — Housekeeping | ~0.5 day | ~4.75 days |

**Total: ~4.75 days** (single developer, including review + testing buffer)

**Effort increases vs. original:** Phase 1 (+0.25d: test_recognition.rs
4th abort site, channel recovery). Phase 2 (+0.25d: 15 methods, AppState
analysis). Phase 3 (+0.75d: 13 test cases up from 8, UxEventSink Serialize
refactor, emit_recognition_ux_events scope).

**Parallelism:** Phase 4 tasks can run alongside Phases 1–3. With two
developers, one handles Phases 1–3 sequentially while the other handles
Phase 4 in parallel → ~4.25 days.

---

## Risk Flags

| Risk | Mitigation |
|------|------------|
| Step 1.2: `recv().await` blocks cooperative shutdown when no audio flows | `Notify`-based cancellation signal inside producer loop; defensive `None` handling on `take_chunk_receiver()` as load-bearing safety net |
| Step 1.1: Early return leaves release path dangling | Guard `handle_ptt_released()` with session-started check |
| Step 2.1: AudioSource trait surface incomplete → compile failures | 15 methods explicitly enumerated in plan; verify with `cargo build` before merging |
| Step 2.1: Object safety (`Send + Sync` bounds on trait) | All methods use `&self`, no generics, no `Self` returns — object-safe by construction |
| Step 2.1: `start()` signature takes `Option<String>` not `Option<&str>` | Match actual signature at [capture.rs L366](../../src/ui-desktop/audio/capture.rs#L366); trait must use owned `String` for `Send` compatibility |
| Step 1.2: Permanent 24 kHz channel loss after abort | After `abort()`, the `take_chunk_receiver_24k()` channel is consumed and cannot be re-taken. Channel recovery note added — either reconstruct `AudioCapture` or add `reset_channel()` method |
| Step 3.1: `emit_ux_event` uses `&impl Serialize` (not object-safe) | Trait method accepts `serde_json::Value` instead — callers pre-serialize. `emit_recognition_ux_events()` refactored to accept `&dyn UxEventSink` |
| Step 3.1: `AppHandle` abstraction adds a refactor layer | Minimal trait (2 methods); `CollectingEventSink` is ~20 lines. Justified by unblocking 574 lines of untested code |
| Step 3.2: 10+ dependencies in test context | Most use real (in-memory) implementations, not mocks. Only AudioCapture and event emission need trait abstractions |
| Step 4.1: `super::*` visibility breaks on test extraction | Use `#[path]` attribute (primary) or directory module — both preserve `super::*` |
| Step 4.4: VadConfig has no runtime consumer yet | `Default` impl ensures zero behavior change; value is testability + future config readiness. `Deserialize` deferred until a consumer exists |

---

## Decisions Log

| Decision | Rationale | Reviewed by |
|----------|-----------|-------------|
| Cooperative shutdown + `Notify` cancellation over `Drop` guard (Step 1.2) | `Drop` can't `.await` JoinHandle in async Rust. `Notify` ensures producer exits even when `recv()` is blocked | Architect: endorsed |
| `AudioSource` trait in `ui-desktop`, not `core` (Step 2.1) | `AudioCapture` is platform-specific (CPAL). Core only sees `mpsc::Receiver<Vec<i16>>` channels — correct abstraction boundary | Architect: endorsed |
| Defensive `None` on `take_chunk_receiver()` is load-bearing, not belt-and-suspenders (Step 1.2) | Timeout fallback to abort still skips cleanup — the `None` path must degrade gracefully | Architect: correction |
| `UxEventSink` trait over `tauri::test::mock_app()` (Step 3.1) | Trait is lightweight (2 methods), avoids Tauri test infrastructure dependency, enables assertion via `CollectingEventSink` | Critic: blocking gap resolved |
| `#[path]` attribute for test extraction (Step 4.1) | Preserves `super::*` visibility without directory restructure. Minimal git diff | Critic: blocking gap resolved |
| `VadConfig` struct over more builder methods (Step 4.4) | 4 parameters is the threshold where a config struct is cleaner. `Deserialize` deferred — no consumer yet | Architect + Critic: endorsed |
| Phase 1 ships before Phase 2 (sequencing) | Bugfixes have no refactoring dependency — coupling them to trait extraction adds unnecessary risk | Both: correction |
| `debug_assert!` over `assert!` for runtime invariant (Step 4.2) | Developer-facing invariant, not recoverable runtime error. Zero overhead in release builds | Architect: endorsed |
| `oneshot` vs `Notify` for producer shutdown (Step 1.2) | `Notify` is simpler (no `Option` unwrap, reusable), but `oneshot` provides stronger "exactly once" semantics. Prefer `Notify` unless the channel is already plumbed | Architect: advisory |
| `AppState` excluded from `AudioSource` trait boundary (Step 2.1) | Tauri commands require `State<AppState>` (Tauri infrastructure) — not in the unit test boundary. `get_status()` and `health_snapshot()` return non-trait types (`AudioCaptureStatus`, `HealthSnapshot`) | R2 review |
| `UxEventSink` uses `serde_json::Value` for object safety (Step 3.1) | `&impl Serialize` is not object-safe for `dyn` dispatch. Pre-serialization at callsite is a minor cost, enables `Arc<dyn UxEventSink>` | R2 review |
| Test case #6 uses `PttPressOutcome::Error` (Step 3.3) | `PttPressOutcome` has only 3 variants: `SessionStarted`, `UnmappedCategory`, `Error`. No `AlreadyActive` variant exists | R2 review |

---

## Review Notes

### Architect Review R1 (2026-03-01)

**Validated claims:**
- Abort panic root cause confirmed at [stream.rs L393–427](../../src/ui-desktop/bridge/stream.rs#L393-L427)
- `AudioCapture::start()` fall-through confirmed at [event_loop.rs L142–156](../../src/ui-desktop/ptt/event_loop.rs#L142-L156)
- Single-threaded runtime invariant confirmed at [actor.rs L77, L415–425](../../src/core/speech/actor.rs#L77)
- Prefix function line numbers drifted ~20–25 lines from review — corrected in plan

**Corrections applied:**
- `shutdown()` at [stream.rs L510–522](../../src/ui-desktop/bridge/stream.rs#L510-L522) added to Step 1.2 scope (same abort pattern, missed in original plan)
- `recv().await` blocking problem identified — `Notify` cancellation added to producer loop design
- 16 kHz path verified NOT vulnerable (taken once at wiring, not managed by bridge producer)
- `with_min_threshold()` does not exist on `VadState` — confirmed `VadConfig` must introduce access to this field
- `SessionConfig` naming collision clarified — `VadConfig` routes through `ActiveSession::new()`, not existing `SessionConfig`
- Sequencing corrected: Step 2 before Step 1 (15-min fix before multi-hour refactor)
- `start_capture()` and `spawn_audio_producer()` have `#[allow(dead_code)]` annotations — confirmed they ARE used (annotation hides bridge-internal usage)

**Verdict:** APPROVE WITH CHANGES (all changes incorporated)

### Critic Review R1 (2026-03-01)

**Blocking gaps resolved:**
1. `AppHandle` untestable in PttEventLoop → `UxEventSink` trait abstraction added (Step 3.1)
2. `super::*` visibility on test extraction → `#[path]` attribute approach specified (Step 4.1)
3. Prefix functions source file clarified → line numbers corrected (Step 4.3)

**High issues resolved:**
- Early return leaves release path dangling → guard added in Step 1.1 scope
- "Manual test" replaced with automated test in Step 3.4
- Trait method surface enumerated (13 methods → 15 methods after R2) in Step 2.1
- VadConfig consumer justified (testability + future config readiness)
- Mock count acknowledged — most dependencies use real implementations, not mocks

**Standing concerns (accepted risks):**
- `AudioCapture.error_flag` (mid-session CPAL error) not addressed by this plan — separate concern, not in review scope
- Phase 3 effort (1.5 days → 2.25 days after R2) may be optimistic given 10+ dependency wiring — buffered in timeline
- `test_recognition.rs` (9 call sites) included in Step 2.1 cascade

**Verdict:** CONDITIONAL APPROVE → conditions met after revision

### R2 Corrections (2026-03-01)

Second review pass verified all claims against source code. Additional
corrections applied:

**Line number drift (5–15 lines):**
- Phase 1.1: L142–156 → L148–164 (handle_ptt_pressed audio failure)
- Phase 1.2: L475 → L472 (stop_capture), L394 → L393 (spawn_audio_producer),
  L434 → L433 (start_capture)
- Phase 2.1: BridgeClient L78 → L66
- Phase 4.1: test block ~429–1698 → ~429–1514 (~1,085 lines, not ~1,269)
- Phase 4.2: run_actor L300 → L286
- Phase 4.4: SessionConfig L129 → L130

**Factual corrections:**
- `PttPressOutcome` has 3 variants (`SessionStarted`, `UnmappedCategory`,
  `Error`) — no `AlreadyActive`. Test case #6 updated to use `Error`
- `start()` signature is `Option<String>`, not `Option<&str>`
- Trait surface expanded 13 → 15 methods (`get_status()`, `health_snapshot()`)
- `AppState` identified as 5th consumer — intentionally excluded from trait
  boundary (Tauri infrastructure dependency)
- `emit_ux_event` uses `&impl Serialize` — not object-safe, requires
  `serde_json::Value` pre-serialization in trait
- `emit_recognition_ux_events()` takes `&AppHandle` directly — must be
  refactored to accept `&dyn UxEventSink`
- `test_recognition.rs` L99 has identical abort-panic bug — added as 4th
  abort site in Phase 1.2
- After abort, 24 kHz channel permanently lost — recovery note added
- `serde::Deserialize` on `VadConfig` deferred — no consumer exists

**Scope additions:**
- 5 new test cases (9–13): session_owner guard, TX4 press/release, event
  coalescing, partials leak guard
- `overlay_tx` added to test infrastructure table
- `oneshot` vs `Notify` decision documented
- Timeline updated: 3.5 days → 4.75 days

---

## Progress Log

| Date | Phase | Status | Notes |
|------|-------|--------|-------|
| 2026-02-28 | — | Plan created | From review §6 action items |
| 2026-03-01 | — | Plan revised (R1) | Architect + critic review incorporated |
| 2026-03-01 | — | Plan revised (R2) | Source-verified corrections: line drift, factual errors, scope additions |
| 2026-03-01 | 1.1 | **Complete** | `AudioCaptureFailedPayload` UX event + early return + release guard |
| 2026-03-01 | 1.2 | **Complete** | `Notify`-based cooperative shutdown, defensive `None` on `take_chunk_receiver()`, all 4 abort sites fixed |
| 2026-03-01 | 2.1 | **Complete** | `AudioSource` trait (15 methods) in `audio/mod.rs`, `impl for AudioCapture`, consumers updated to `Arc<dyn AudioSource>` |
| 2026-03-01 | 3.1 | **Complete** | `UxEventSink` trait + `CollectingEventSink` in `ux_events.rs`, `emit_recognition_ux_events` refactored to `&dyn UxEventSink` |
| 2026-03-01 | 3.2 | **Complete** | `make_test_context()` with `MockAudioSource`, `StubRecognizerBackend`, 10+ real dependencies wired |
| 2026-03-01 | 3.3 | **Complete** | 14 test cases (see [Test Coverage Reconciliation](#test-coverage-reconciliation)) |
| 2026-03-01 | 3.4 | **Complete** | `test_ptt_press_audio_start_fails` + `test_audio_capture_failed_has_correct_payload` |
| 2026-03-01 | 4.1 | **Complete** | `orchestrator_tests.rs` (1,266 lines) via `#[path]` attribute |
| 2026-03-01 | 4.2 | **Complete** | `debug_assert!(runtime_flavor() == CurrentThread)` at `actor.rs` L287 |
| 2026-03-01 | 4.3 | **Complete** | `prefix_resolver.rs` (422 lines, 20 tests) — exceeded plan's 3-test target |
| 2026-03-01 | 4.4 | **Complete** | `VadConfig` struct + `Default` + `from_config()`, threaded through `ActiveSession::new()` |

---

## Test Coverage Reconciliation

Phase 3.3 planned 13 test cases. Implementation delivered 14 tests initially,
with 6 planned tests deprioritized (blocked by test infrastructure scope) and
7 substitute tests added (covering regression paths discovered during
implementation). A follow-up pass unblocked 5 of the 6 deprioritized tests
by adding three new test backends (`FailableStubBackend`,
`IntentReturningBackend`, `PartialEmittingBackend`) and a parameterised
`TestContextConfig` factory. The test suite now has **19 tests**.

### Planned tests — implemented (12 of 13)

| Plan # | Implemented test | Notes |
|--------|-----------------|-------|
| 1 | `test_tx1_press_release_round_trip` | Full press → release with Jester comms |
| 2 | `test_ptt_press_audio_start_fails` | Phase 3.4 verification |
| 3 | `test_timeout_auto_finalization` | Short timeout via `TestContextConfig.session_timeout` (was incorrectly marked as blocked — `SpeechHandle::new()` already accepts `session_timeout: Duration`) |
| 4 | `test_rapid_press_release_press` | Double-cycle clean restart |
| 5 | `test_bridge_ws_not_connected` | Vosk path works without WS |
| 6 | `test_ptt_press_outcome_error` | `FailableStubBackend` with configurable `start_session()` failure |
| 7 | `test_no_listener_on_frequency` | Empty WorldModel → overlay warning |
| 8 | `test_blocked_dispatch` | `IntentReturningBackend` returns real Jester intent → `CoreRuntime` has no tool handler → `DispatchOutcome::Blocked` |
| 9 | `test_ptt_release_without_prior_press` | No-op guard on release |
| 10 | `test_tx4_system_agent_press` | TX4 routes to agent, no Vosk session |
| 12 | `test_event_coalescing_no_duplicate_begin` | Loop-level test via `run_ptt_event_loop` with rapid `PttEvent::Pressed` injection |
| 13 | `test_partials_stop_after_session_end` | `PartialEmittingBackend` emits partials; test verifies partials task is cleaned up after release |

### Planned tests — deprioritized (1 of 13)

| Plan # | Test | Blocker | Unblocking work |
|--------|------|---------|-----------------|
| 11 | TX4 release path (agent UX events) | TX4 release sets `release_ctx = None`, skipping Vosk dispatch; agent UX events require agent service connection | Partial coverage via `test_active_tx_lifecycle` + `test_overlay_broadcast_receives_payloads` |

**Test infrastructure additions (follow-up pass):**

- `FailableStubBackend`: `RecognizerBackend` whose `start_session()` can be
  toggled to fail via `AtomicBool`, forcing `PttPressOutcome::Error`.
- `IntentReturningBackend`: Returns a pre-configured `RecognitionOutcome`
  from `end_session()`, exercising the dispatch path with real intents.
- `PartialEmittingBackend`: Returns queued partial texts from
  `partial_result()`, verifying the partials task lifecycle.
- `TestContextConfig`: Parameterises `make_test_context()` with injectable
  `backend` and `session_timeout`, replacing the hardcoded defaults.

### Substitute tests — added (7 new)

| Test | Why added |
|------|-----------|
| `test_audio_capture_failed_has_correct_payload` | Frontend relies on specific `AudioCaptureFailedPayload` fields (`error`, `observedAt`) — discovered during Phase 1.1 implementation |
| `test_session_owner_guard_rejects_press` | Concurrency guard between PTT and `test_recognition` — if broken, both paths fire simultaneously |
| `test_audio_already_running_skips_start` | Double-start is a real scenario (audio persists across sessions); regressions cause CPAL errors |
| `test_press_clears_stale_partials_task` | Leaked partials tasks from rapid press/press (no release) accumulate; indirect coverage for planned test #13 |
| `test_event_ordering` | Frontend uses `ptt_session_begin`/`ptt_session_end` ordering for state machine transitions — order violation corrupts UI state |
| `test_active_tx_lifecycle` | `ActiveTx` drives VR overlay and dashboard radio indicator — wrong transitions produce visual glitches |
| `test_overlay_broadcast_receives_payloads` | Verifies `overlay_tx` broadcast channel wiring; partial coverage for planned test #11 (TX4 round-trip) |

### Exit criteria assessment

- **≥12 test cases passing:** ✅ 19 tests (14 original + 5 follow-up)
- **`cargo test -p launcher -- event_loop` green:** ✅
- **Phase 1.1 automated coverage:** ✅ `test_ptt_press_audio_start_fails` + `test_audio_capture_failed_has_correct_payload`
