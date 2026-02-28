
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

**16 kHz path is NOT vulnerable:** The 16 kHz receiver is taken once at
wiring time in [wiring.rs L155](../../src/ui-desktop/wiring.rs#L155) and
handed to `SpeechHandle`. It is not managed by the bridge producer and is
not affected by abort.

**Verification:**

- Regression test: `start_capture()` → `stop_capture()` → `start_capture()` — no panic.
- Test with blocked recv: `stop_capture()` when no audio chunks are in flight — verify timeout fires and receiver is recovered via `Notify`.
- Test rapid press/release/press: verify audio flows after restart.
- Test that `take_chunk_receiver()` returning `None` degrades gracefully (no panic, warning logged).

**Effort:** Medium (~3–4 hours)

---

## Phase 2 — Trait Extraction

*Extract `AudioSource` trait to unblock Phase 3 testing.*

### 2.1 Extract `AudioSource` trait from `AudioCapture`

**Source:** [Review §6, Item #2](../design/intent-audio-pipeline-review.md#tier-1--high-impact-address-now)

`AudioCapture` in [capture.rs](../../src/ui-desktop/audio/capture.rs) directly
creates CPAL streams, SPSC rings, and drain threads. There is no abstraction
boundary — all consumers hold `Arc<AudioCapture>`. This blocks deterministic
integration testing of the PTT pipeline.

**Trait surface (13 methods across all consumers):**

| Method | Consumer(s) | Notes |
|--------|-------------|-------|
| `start(device: Option<&str>) → Result<()>` | PttEventLoop | `Box<dyn Error>` return |
| `stop()` | PttEventLoop | |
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
| `get_rms_level() → f32` | PttEventLoop, status commands | |

**Steps:**

1. Define `pub trait AudioSource: Send + Sync` in
   [src/ui-desktop/audio/mod.rs](../../src/ui-desktop/audio/mod.rs) (or a
   new `audio/source.rs`). Include all 13 methods. Use
   `Result<(), Box<dyn std::error::Error + Send + Sync>>` for `start()`.

2. Implement `AudioSource for AudioCapture`.

3. Update consumers to `Arc<dyn AudioSource>`:
   - [PttEventLoopContext](../../src/ui-desktop/ptt/event_loop.rs#L38):
     `audio_capture: Arc<dyn AudioSource>`
   - [BridgeClient](../../src/ui-desktop/bridge/stream.rs#L78):
     `audio_capture: Arc<dyn AudioSource>`
   - [test_recognition.rs](../../src/ui-desktop/commands/test_recognition.rs):
     uses `AudioCapture` at 9 call sites — update to trait methods
   - [wiring.rs](../../src/ui-desktop/wiring.rs#L164): construction site,
     passes `audio_capture.clone()` to `BridgeClient::new()` — update
     signature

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
```
trait UxEventSink: Send + Sync {
    fn emit_ux_event(&self, event: UxEventPayload);
    fn emit_overlay(&self, payload: OverlayPayload);
}
```

Implement for `AppHandle` (production) and `CollectingEventSink` (test — stores
events in `Arc<Mutex<Vec<...>>>` for assertion). Replace `app_handle: AppHandle`
in `PttEventLoopContext` with `event_sink: Arc<dyn UxEventSink>`.

**Effort:** Small (~2 hours)

### 3.2 Create test infrastructure

Create `src/ui-desktop/ptt/event_loop_tests.rs`.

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
| 3 | PTT press → timeout → auto-finalization | Session finalized after 20s timeout, `ptt_session_end` with `timedOut: true` |
| 4 | Rapid press/release/press | Second press starts cleanly after first release completes |
| 5 | Bridge WS not connected | Vosk 16 kHz path produces result; bridge failure doesn't affect dispatch |
| 6 | `SpeechHandle.press()` returns `PttPressOutcome::AlreadyActive` | Session not double-started, UX event reflects state |
| 7 | `WorldModel` returns context with no frequency match | "No listener" UX feedback emitted |
| 8 | `PttDispatcher.dispatch()` returns `Blocked` | `tool_blocked` UX event with `blockedReason` |

**Effort:** Medium (~4–6 hours)

### 3.4 Automate Step 1.1 verification

Add a test using `MockAudioSource` configured to fail on `start()`:
- Assert: `audio_capture_failed` UX event emitted via `CollectingEventSink`
- Assert: no `speech_handle.press()` call
- Assert: subsequent PTT release is a no-op (no panic, no dispatch)

This replaces the "manual test" verification from Phase 1.

**Effort:** Small (~1 hour)

**Phase 3 exit criteria:**
- ≥8 test cases passing in `event_loop_tests.rs`
- `cargo test -p naval-aviation-launcher -- event_loop` green
- Phase 1.1 (audio failure) has automated coverage

---

## Phase 4 — Housekeeping (independent, parallel)

*Each task is independently shippable. No ordering dependencies.*

### 4.1 Extract orchestrator tests into `orchestrator_tests.rs`

**Source:** [Review §6, Item #5](../design/intent-audio-pipeline-review.md#tier-2--valuable-schedule-soon)

Move the `#[cfg(test)] mod tests` block (lines ~429–1698, ~1,269 lines, 33
test functions) from [orchestrator.rs](../../src/core/speech/orchestrator.rs#L429)
into a separate file.

**Module structure approach:** Restructure `orchestrator.rs` into a directory:
`orchestrator/mod.rs` + `orchestrator/tests.rs`. This preserves `super::*`
access from tests to private orchestrator internals without promoting anything
to `pub(crate)`. The `OrchestratorTestExt` trait and `make_orchestrator()` move
with the tests. Update `mod.rs` (or parent module declaration) to use
`mod orchestrator;` as a directory module.

**Alternative (if directory restructure is undesirable):** Use
`#[cfg(test)] #[path = "orchestrator_tests.rs"] mod tests;` in
`orchestrator.rs`. This also preserves `super::*` access without changing
directory structure.

**Verification:** `cargo test -p naval-aviation-core -- orchestrator` — all 33
tests pass.

**Effort:** Small (~1 hour)

### 4.2 Document single-threaded runtime invariant

**Source:** [Review §5.6](../design/intent-audio-pipeline-review.md#56-single-threaded-runtime-invariant)

The `tokio::select!` correctness in `run_actor()` at
[actor.rs L300](../../src/core/speech/actor.rs#L300) depends on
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
`prefix_resolver.rs`:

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
6. Implement `serde::Deserialize` on `VadConfig` so it can be loaded from
   settings files in the future.

**Config source (current):** `VadConfig::default()` — no runtime config UI
or file source yet. The immediate value is: (a) tests can override thresholds,
(b) future per-aircraft profiles or settings UI can inject values without code
changes, (c) `min_threshold` becomes reachable.

**Do NOT route through `SessionConfig`** — that struct at
[speech/mod.rs L129](../../src/core/speech/mod.rs#L129) holds session-start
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
| Phase 1 — Bugfixes | ~0.5 day | ~0.5 day |
| Phase 2 — Trait Extraction | ~1 day | ~1.5 days |
| Phase 3 — PttEventLoop Tests | ~1.5 days | ~3 days |
| Phase 4 — Housekeeping | ~0.5 day | ~3.5 days |

**Total: ~3.5 days** (single developer, including review + testing buffer)

**Parallelism:** Phase 4 tasks can run alongside Phases 1–3. With two
developers, one handles Phases 1–3 sequentially while the other handles
Phase 4 in parallel → ~3 days.

---

## Risk Flags

| Risk | Mitigation |
|------|------------|
| Step 1.2: `recv().await` blocks cooperative shutdown when no audio flows | `Notify`-based cancellation signal inside producer loop; defensive `None` handling on `take_chunk_receiver()` as load-bearing safety net |
| Step 1.1: Early return leaves release path dangling | Guard `handle_ptt_released()` with session-started check |
| Step 2.1: AudioSource trait surface incomplete → compile failures | 13 methods explicitly enumerated in plan; verify with `cargo build` before merging |
| Step 2.1: Object safety (`Send + Sync` bounds on trait) | All methods use `&self`, no generics, no `Self` returns — object-safe by construction |
| Step 3.1: `AppHandle` abstraction adds a refactor layer | Minimal trait (2 methods); `CollectingEventSink` is ~20 lines. Justified by unblocking 574 lines of untested code |
| Step 3.2: 10+ dependencies in test context | Most use real (in-memory) implementations, not mocks. Only AudioCapture and event emission need trait abstractions |
| Step 4.1: `super::*` visibility breaks on test extraction | Use `#[path]` attribute or directory module — both preserve `super::*` |
| Step 4.4: VadConfig has no runtime consumer yet | `Default` impl ensures zero behavior change; value is testability + future config readiness |

---

## Decisions Log

| Decision | Rationale | Reviewed by |
|----------|-----------|-------------|
| Cooperative shutdown + `Notify` cancellation over `Drop` guard (Step 1.2) | `Drop` can't `.await` JoinHandle in async Rust. `Notify` ensures producer exits even when `recv()` is blocked | Architect: endorsed |
| `AudioSource` trait in `ui-desktop`, not `core` (Step 2.1) | `AudioCapture` is platform-specific (CPAL). Core only sees `mpsc::Receiver<Vec<i16>>` channels — correct abstraction boundary | Architect: endorsed |
| Defensive `None` on `take_chunk_receiver()` is load-bearing, not belt-and-suspenders (Step 1.2) | Timeout fallback to abort still skips cleanup — the `None` path must degrade gracefully | Architect: correction |
| `UxEventSink` trait over `tauri::test::mock_app()` (Step 3.1) | Trait is lightweight (2 methods), avoids Tauri test infrastructure dependency, enables assertion via `CollectingEventSink` | Critic: blocking gap resolved |
| `#[path]` attribute for test extraction (Step 4.1) | Preserves `super::*` visibility without directory restructure. Minimal git diff | Critic: blocking gap resolved |
| `VadConfig` struct over more builder methods (Step 4.4) | 4 parameters is the threshold where a config struct is cleaner. Enables `Deserialize` for future settings file | Architect + Critic: endorsed |
| Phase 1 ships before Phase 2 (sequencing) | Bugfixes have no refactoring dependency — coupling them to trait extraction adds unnecessary risk | Both: correction |
| `debug_assert!` over `assert!` for runtime invariant (Step 4.2) | Developer-facing invariant, not recoverable runtime error. Zero overhead in release builds | Architect: endorsed |

---

## Review Notes

### Architect Review (2026-03-01)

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

### Critic Review (2026-03-01)

**Blocking gaps resolved:**
1. `AppHandle` untestable in PttEventLoop → `UxEventSink` trait abstraction added (Step 3.1)
2. `super::*` visibility on test extraction → `#[path]` attribute approach specified (Step 4.1)
3. Prefix functions source file clarified → line numbers corrected (Step 4.3)

**High issues resolved:**
- Early return leaves release path dangling → guard added in Step 1.1 scope
- "Manual test" replaced with automated test in Step 3.4
- Trait method surface enumerated (13 methods) in Step 2.1
- VadConfig consumer justified (testability + future config readiness)
- Mock count acknowledged — most dependencies use real implementations, not mocks

**Standing concerns (accepted risks):**
- `AudioCapture.error_flag` (mid-session CPAL error) not addressed by this plan — separate concern, not in review scope
- Phase 3 effort (1.5 days) may be optimistic given 10+ dependency wiring — buffered in timeline
- `test_recognition.rs` (9 call sites) included in Step 2.1 cascade

**Verdict:** CONDITIONAL APPROVE → conditions met after revision

---

## Progress Log

<!-- Update this section as phases are completed -->

| Date | Phase | Status | Notes |
|------|-------|--------|-------|
| 2026-02-28 | — | Plan created | From review §6 action items |
| 2026-03-01 | — | Plan revised | Architect + critic review incorporated |
