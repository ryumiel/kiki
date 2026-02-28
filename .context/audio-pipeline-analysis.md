# Audio Pipeline Architecture Analysis

Date: Feb 2026 · Verified against source

## Data Flow

```
[Microphone]
     │
     ▼
[CPAL Callback] ──f32 samples──▶ [Lock-free SPSC Ring]    capture.rs:376-389
     │                                    │
     ▼                                    ▼
[AtomicU32 RMS level]            [Drain Thread – 5 ms poll]
                                          │
                              ┌───────────┴───────────┐
                              ▼                       ▼
                     [rubato SincFixedIn]     [Preroll Ring Buffer]
                     device-rate → 24 kHz     (0.5 s for PTT latency)
                              │
                              ▼  (mpsc channel, cap=100)
                     [SpeechHandle.push_audio_chunk_24k]
                              │
                              ▼  (mpsc channel, cap=256)
                     [run_actor tokio::select!]
                              │
                              ▼
                [RecognitionOrchestrator.on_audio_chunk_24k_async]
                              │
                    ┌─────────┴─────────┐
                    ▼                   ▼
           [24 kHz Ring Buffer]  [Polyphase FIR 24→16 kHz]
           (10 s for fallback)   (stateful resampler)
                                        │
                                        ▼
                                [VAD: RMS + EMA noise floor]
                                        │
                               ┌────────┴────────┐
                               ▼                 ▼
                          [SILENCE]          [VOICED]
                          skip chunk              │
                                                  ▼
                                        [Vosk Worker Thread]
                                        circuit-breaker restart
                                                  │
                                    ┌─────────────┴─────────────┐
                                    ▼                           ▼
                             [Final Result]            [Partial Polls]
                                    │                  → 2-stage grammar
                                    │                    state machine
                                    ▼
                          [SessionFinalizer]
                                    │
                       ┌────────────┼────────────┐
                       ▼            ▼            ▼
                  [Intent]    [Low confidence]  [Error]
                  dispatch    → Fallback via     │
                       │        Agent Service    ▼
                       ▼        (WebSocket)   [Logged]
                [PttDispatcher]
                       │
                       ▼
                [DCS World / VAICOM]
```

### Module stats

- 24 source files, ~487 KB total
- 26 `#[cfg(test)]` modules
- Zero `unsafe` blocks

---

## Strengths

### S1. Zero-mutex audio callback

`capture.rs:376-389` — The CPAL callback uses a lock-free SPSC ring buffer
(`ringbuf::HeapRb`) and `AtomicU32` for RMS. Zero mutex acquisitions on the hot
audio thread. Correct design for real-time audio; any contention would cause
glitches.

### S2. Circuit-breaker restart pattern

`worker.rs:62-170` — The Vosk worker implements a circuit breaker: auto-restart
on panic (max 3 retries via `RestartState`), then fast-fail all subsequent
requests. Lock ordering is documented (`restart_state` → `inner`,
`worker.rs:153`) to prevent deadlocks.

### S3. Stateful polyphase resampler

`resampler.rs:48-165` — `ResamplerState` carries the last 17 input samples
(`HISTORY_LEN = TAPS_PER_PHASE * PHASES - 1`) across chunk boundaries,
eliminating the 0.3 ms transient that stateless approaches produce. Correctly
zeroed on `reset()` to prevent cross-session contamination. Tests explicitly
verify boundary-transient elimination.

### S4. Adaptive VAD with safety floor

`vad.rs:51-141` — EMA-based noise floor that only updates during silence
(preventing speech from inflating the estimate). Fields:
- `ema_factor`: typically 4.0 (speech must be 4× louder than noise floor)
- `alpha`: 0.05 adaptation rate
- `min_threshold`: 100.0 RMS absolute floor (prevents collapse during sustained
  silence)
- `hangover_chunks`: 3 (~60 ms) to prevent consonant clipping

Well-tuned for cockpit noise profiles.

### S5. Borrowed-context finalizer pattern

`finalizer.rs:27-33` — `SessionFinalizer<'a>` borrows into the orchestrator's
state (`&'a dyn RecognizerBackend`, `&'a IntentCatalog`, etc.) instead of
requiring `Arc` on `Box<dyn RecognizerBackend>`. Short-lived struct constructed
once per `on_ptt_release_async()` call; keeps finalization cleanly separated from
the orchestrator without ownership gymnastics.

### S6. Two-stage grammar swap with 500 ms stabilisation window

`session_state.rs:131-165` — `evaluate_partial()` waits 500 ms (hardcoded at
line 163) before swapping grammars, preventing false swaps from transient partial
results. Pure-logic design (no I/O) with thorough tests covering all stage
transitions (same intent within window, same intent after window, different
intent reset, parameter stage no-op).

### S7. Dual-buffer architecture

`audio_buffer.rs:23-28` — `AudioDualBuffer` has:
- `buffer_24k: VecDeque<i16>` — ring buffer, capped at 240,000 samples (10 s at
  24 kHz)
- `chunks_16k: Vec<Vec<i16>>` — accumulated resampled chunks for Vosk
- `resampler_state: ResamplerState` — carries polyphase FIR state across chunks

The 24 kHz buffer is always fed in `on_audio_chunk_24k_async` regardless of VAD
decisions, ensuring fallback always has complete audio.

### S8. Comprehensive test coverage

26 `#[cfg(test)]` modules across the speech subsystem. The resampler has
frequency-domain anti-aliasing tests, pitch-shift verification, and
boundary-transient verification. Zero `unsafe` blocks in the entire speech
module.

### S9. 0.5 s preroll buffer for PTT press latency

`capture.rs:18` — `PREROLL_SAMPLES = 12000` (0.5 s at 24 kHz). The preroll ring
buffer captures audio before the PTT press event to compensate for human
reaction time — critical UX feature for flight-sim radio comms.

---

## Weaknesses

### W1. Double resampling path — High impact

`capture.rs` + `resampler.rs:83-165`

The pipeline resamples twice: rubato device-rate → 24 kHz (UI layer), then
polyphase FIR 24 → 16 kHz (core speech). Each pass introduces quantization
error. A single device-rate → 16 kHz decimation would be higher quality and
~30 % fewer CPU cycles. The intermediate 24 kHz rate exists because fallback and
preroll use it — a valid design constraint.

### W2. Orchestrator complexity hotspot — Medium impact

`orchestrator.rs` (1,582 lines)

`on_audio_chunk_24k_async` (lines 202-262) interleaves buffer management, VAD,
`push_audio`, chunk counting, and partial polling in one function.
`on_ptt_release_async` (lines 264-358) extracts 7 metrics fields into local
variables, then destructures `ActiveSession` into 7 more fields — 14 distinct
bindings across two blocks before constructing `SessionFinalizer`.

### W3. Drain thread uses polling sleep — Low impact

`capture.rs:426`

`thread::sleep(Duration::from_millis(5))` when the SPSC buffer is empty. Up to
5 ms latency and unnecessary CPU wake cycles. In practice the thread is busy
during active speech so the impact is limited to idle-state power consumption.

**Constraint**: The drain thread reads from a lock-free SPSC ring buffer, not a
channel. Replacing the sleep with a channel-based blocking recv would require
pushing from the CPAL callback into a channel — adding allocation on the hot
audio thread, violating the zero-mutex design praised in S1. Only a
condvar/notify mechanism (e.g. `parking_lot::Condvar` + flag) is viable without
regressing real-time audio safety.

### W4. Per-chunk heap allocation in push_audio — Low impact

`worker.rs:225-240`

`push_audio()` takes `&AudioChunk` and calls `chunk.clone()` to build
`WorkerCommand::PushAudio`. `AudioChunk` contains `Vec<i16>` + `u64`, so each
clone heap-allocates ~2 KB (960 samples × 2 bytes) at ~33 Hz = ~66 KB/s of
allocation churn. The retry path on circuit-breaker restart clones again. Modern
allocators handle this in <1 μs per alloc, so the practical impact is minimal
unless profiling shows pressure.

### W5. Hardcoded 20 s session timeout — Medium impact

`actor.rs:15`

`SESSION_TIMEOUT = Duration::from_secs(20)` is not configurable per-session or
per-mode. Too long for rapid test iteration, potentially too short for complex
parameter-capture sequences.

### W6. Timeout path discards recognition result — High impact

`actor.rs:396-398`

When the 20 s timeout fires, `orchestrator.on_ptt_release_async().await` is
called but the result is assigned to `_result` and dropped. If a valid intent
was recognized, it is silently lost. Additionally, `on_ptt_release_async`
hardcodes `timed_out: false` (orchestrator.rs:353), so even if the result were
captured, the metrics would not record that a timeout occurred — the
orchestrator has no way to know it was called from the timeout path.

### W7. Silent chunk drops at mpsc boundary — Medium impact

`capture.rs:446`

`let _ = drain_tx.try_send(chunk)` — send failure is silently ignored. The
`dropped_capture_count` (field declaration at capture.rs:310, `fetch_add` in
CPAL callback at capture.rs:386) only tracks raw SPSC-level drops (f32 samples
overflowing the cpal callback ring buffer), not resampled 24 kHz chunk drops at
the drain thread → speech actor boundary. Audio loss at this point is
undetectable in metrics.

**Note (code-verified contract mismatch):** The PTT event loop currently reports
`audio_capture.dropped_capture_count()` to the speech actor immediately before
PTT release and describes it as “cpal drain thread `try_send` drops”. In source,
that counter is incremented on **SPSC raw sample overflow** in the CPAL callback,
not on drain-thread `try_send` failure. As a result, `SessionMetrics` is at risk
of misreporting the failure mode (sample-level overflow vs chunk enqueue drops).

### W8. `TokioMutex` held across `.await` on `recv_chunk` — Low impact

`capture.rs:503-504`

```rust
self.chunk_rx.lock().await.recv().await
```

The mutex guard is held across the `.await` on `recv()`. Only one consumer
exists today, but the API does not enforce single-consumer semantics. Adding a
second consumer would serialize all audio reception.

### W9. Grammar swap creates entirely new Vosk recognizer — Medium impact

`worker.rs:413`

Stage-2 recognition calls `vosk::Recognizer::new_with_grammar(model_ref,
16_000.0, &grammar_refs)`, creating a brand-new recognizer and discarding all
accumulated internal Vosk decoding state from stage-1. The Vosk C API does not
support in-place grammar changes, so this is unavoidable with the current
engine, but it means the parameter-capture recognizer starts cold.

---

## Decision: One CPAL Input Stream, Split Internally

We will **not** open the input device twice. On Windows, dual-stream capture from
the same device can cause driver instability.

Instead, keep one CPAL input stream and split downstream processing internally:
- A **24 kHz branch** for preroll + Agent fallback framing (maintains existing
  24 kHz fallback contract)
- A **16 kHz branch** for Vosk (fed by a direct device-rate → 16 kHz
  conversion, single resampling stage)

### Why this approach

- Avoids device-driver instability from dual-stream capture.
- Vosk receives 16 kHz audio with one resampling pass instead of two, while
  preserving the 24 kHz audio needed for fallback.
- Enables independent backpressure / drop policies per branch (recognition should
  not be slowed by fallback).

### Requirements

- Add a shared monotonic timebase (sample counter–derived timestamps) so 24 kHz
  and 16 kHz audio remain debuggably aligned.
- Track **per-branch** drop counters (raw SPSC overflow vs 24 kHz chunk drops vs
  16 kHz/Vosk enqueue drops).

---

## Recommended Work (execution order)

Items are ordered by dependency chain rather than severity tier. Steps 1–3 are
independent low-effort commits. Steps 4–7 must be sequenced carefully as they
progressively reshape capture.rs and the audio flow. Steps 5 and 7 are
independent of each other (the 16 kHz path bypasses the orchestrator).

**Dependency chains:**
- **W6 fix:** step 1 (consolidated — both the metrics fix and result handling)
- **capture.rs progression:** step 3 → step 4 → step 6 → step 7 (metrics →
  concurrency → polling → resampling)
- Steps 5 and 7 are **independent** — the dual-resampling change (step 7)
  operates in capture.rs (UI layer drain thread) and resampler.rs, while the
  orchestrator refactor (step 5) operates in orchestrator.rs (core). The 16 kHz
  path bypasses the orchestrator entirely; the orchestrator still receives
  24 kHz chunks as before.

| Step | Severity | Issue | Fix | Why this order | File | Effort |
|------|----------|-------|-----|----------------|------|--------|
| 1 | P0 | Timeout path: result discarded + `timed_out` hardcoded to false (W6) | **Actor:** on timeout, finalize and **store** the `RecognitionResult` + `timed_out=true` in actor state; on subsequent `release()`, return the stored result instead of `"no active recognition session"`. **Orchestrator:** replace the manual `SessionMetrics { .. timed_out: false }` construction with `SessionMetrics::from_session(&session, outcome, timed_out)` so metrics can be truthy. Avoid Tauri events as the default (keeps core/UI separation and headless parity). | Correctness bug — results are currently lost; metrics lie. Storing the timeout result preserves the existing UI flow (dispatch still happens at real release when radio context is available). | actor.rs, orchestrator.rs | Low |
| 2 | P3 | Session timeout not configurable (W5) | Accept `Duration` parameter in `SpeechHandle::new` | Touches the same actor.rs code area as step 1 — natural follow-up | actor.rs:15 | Low |
| 3 | P0 | Drop counters are conflated / misreported (W7) | Split into **two explicit counters**: (a) raw SPSC overflow (CPAL callback → SPSC ring) and (b) drain-thread **chunk enqueue drops** (`try_send` failure). Add a second `AtomicU32` on `AudioCapture` for drain-thread drops (UI-layer metric, not `ActiveSession`). Replace `let _ = drain_tx.try_send(chunk)` with `if drain_tx.try_send(chunk).is_err() { counter.fetch_add(1, ..) }`. Update wiring so `SessionMetrics` receives the chunk-drop counter (and keep the raw overflow counter separately for diagnostics). Rename fields / comments to match reality. Update doc comments in `metrics.rs` and the metrics table in `architecture.md`. | Low-effort, high debugging value. Do this before capture.rs refactors so later changes keep correct telemetry. | capture.rs, ptt/event_loop.rs, speech/actor.rs, metrics.rs, architecture.md | Low |
| 4 | P1 | `TokioMutex<Receiver>` allows multiple consumers (W8) | Replace with `take_receiver() -> Option<Receiver>` so `recv().await` runs without a mutex guard. Note: `drain_pending_chunks()` also locks `chunk_rx` and must migrate to use the same taken receiver. | Touches capture.rs concurrency model; clean this up before the bigger capture.rs changes in steps 6–7 | capture.rs:503-504 | Medium |
| 5 | P3 | Orchestrator complexity (W2) | Refactor to Mediator pattern (see below) | Independent of step 7. Worth doing for maintainability but does not block the dual-resampling change since the 16 kHz path bypasses the orchestrator | orchestrator.rs | **High** |
| 6 | P2 | Drain thread 5 ms polling sleep (W3) | Optional, measurement-driven: replace with a **notify-based** wakeup that does not add blocking/mutex contention on the CPAL callback. Candidates: `thread::park_timeout()` + `unpark()` (lightweight) or `parking_lot::Condvar` + flag (acceptable if callback side stays lock-free). | Helps idle power/latency; schedule after correctness + metrics unless profiling shows it impacts perceived responsiveness. | capture.rs:426 | Medium |
| 7 | P2 | Double resampling on the Vosk path (W1) | Add second resample tap in drain thread: device-rate → 16 kHz directly for Vosk, keep device-rate → 24 kHz only for preroll/fallback | **Highest effort, most files touched.** Depends on: drop counter (step 3), receiver cleanup (step 4), drain-thread rework (step 6). Independent of orchestrator refactor (step 5) | capture.rs, resampler.rs | High |

### Acceptance criteria (architect-approved)

**Step 1 (timeout correctness):**
- If a session times out, a later `release()` returns the finalized `RecognitionResult` (no silent loss).
- A subsequent `press()` after a timeout clears any stored timeout result, preventing stale results from leaking into a new session.
- `SessionMetrics.timed_out` is true for timeout-finalized sessions.
- Both the timeout path and the normal `on_ptt_release_async` path use `SessionMetrics::from_session()` — no manual `SessionMetrics { .. }` construction remains.

**Step 3 (drop telemetry correctness):**
- A new `AtomicU32` counter on `AudioCapture` tracks drain-thread `try_send` failures (i.e. replace `let _ = drain_tx.try_send(chunk)` with `if drain_tx.try_send(chunk).is_err() { counter.fetch_add(1, ..) }`).
- `SessionMetrics.dropped_capture_chunks` (or the equivalent renamed field) receives the drain-thread chunk-drop counter from the PTT event loop.
- The existing raw SPSC overflow counter (`dropped_capture_count`) is renamed to clarify it tracks per-sample overflow in the CPAL callback, not chunk-level drops.
- Doc comments in `metrics.rs` and the metrics table in `architecture.md` are updated to match the actual counter semantics.

**Step 4 (receiver cleanup):**
- `recv_chunk()` and `drain_pending_chunks()` both use the taken receiver (both currently go through `chunk_rx.lock().await`, so both must migrate to the `take_receiver()` pattern).

**Step 7 (resampling split safety):**
- Vosk receives 16 kHz audio produced by a single device-rate → 16 kHz conversion (no 24→16 double-pass on the Vosk path).
- The 24 kHz branch remains unchanged for preroll + fallback, and per-branch drop counters are still reported accurately.
- **Prerequisite:** A backpressure model covering all three branch points (SPSC → 24 kHz, SPSC → 16 kHz, actor mpsc) must be documented before implementation begins (see Cascading Backpressure below).

### Orchestrator refactoring: Mediator pattern (W2)

The orchestrator (1,582 lines) currently owns five concerns in one struct:
session lifecycle, audio ingestion, partial-result polling, finalization, and
fallback routing. The original recommendation ("extract helpers") reduces line
count but doesn't fix the structural problem — the orchestrator still
orchestrates *and* processes.

`ActiveSession` already lives in `session_state.rs` and owns `AudioDualBuffer`,
`VadState`, stage state, and all per-session counters. The reason audio
processing lives in the orchestrator is that `on_audio_chunk_24k_async` and
`check_partial_result` reach back into `self.backend` and `self.catalog` —
cross-cutting dependencies that prevent the session from being self-contained.

**Proposed decomposition:**

1. **Move audio ingestion into `ActiveSession`** — add a method:
   ```rust
   impl ActiveSession {
       pub fn ingest_audio(
           &mut self,
           samples: &[i16],
           session_start: Instant,
       ) -> IngestResult {
           // push_chunk_24k, take_16k_chunks, VAD, build AudioChunk
           // returns: chunks to push to backend + whether to poll partials
       }
   }
   ```
   `IngestResult` contains a `Vec<AudioChunk>` of voiced chunks to forward to
   the backend, plus a `should_poll_partial: bool` flag. The session handles its
   own data; the orchestrator just iterates the result.

2. **Move partial dispatch into `ActiveSession`** — `evaluate_partial` already
   returns `StageAction`. Extend the session to also own the poll-count
   increment and partial text storage, so the orchestrator just calls
   `session.evaluate_and_advance(partial_text, now)` and dispatches the returned
   `StageAction`.

   **Borrow-checker note:** `check_partial_result` currently borrows `&mut self`
   to access both `self.backend` and `self.active_session` simultaneously. The
   mediator pattern must break this split-borrow conflict. Recommended approach:
   have `ingest_audio` / `evaluate_and_advance` return a `PartialPollRequest`
   value-type that the orchestrator fulfills in a separate statement (backend
   call after session borrow is released), avoiding the need for simultaneous
   mutable access to both fields.

3. **Orchestrator becomes a pure Mediator** — its methods become:
   - Receive input → delegate to session → forward audio chunks to backend →
     dispatch stage actions (grammar swap via grammar manager, finalization via
     `SessionFinalizer`)
   - No buffer management, no VAD logic, no chunk counting
   - Target: ~300 lines including constructors and tests

This preserves the existing `SessionFinalizer` extraction (S5) and extends the
same principle to audio ingestion. The orchestrator mediates between the backend,
catalog, grammar manager, and active session — but holds no processing logic
itself.

### Not recommended

| # | Original rec | Reason to skip |
|---|-------------|----------------|
| — | `Arc<[i16]>` for audio chunks (M3) | ~66 KB/s allocation churn is negligible on modern allocators. `Arc<[i16]>` is awkward to construct; `Arc<Vec<i16>>` adds an extra indirection. If profiling does show allocator pressure, consider `bytes::Bytes` for zero-copy refcounted slicing instead — it has an ergonomic API and is already battle-tested in the Tokio ecosystem. |
| — | `tracing` migration (L3) | Orthogonal to the audio pipeline. Worth doing project-wide, not as an audio-specific task. |
| — | Runtime SNR estimator (L1) | Nice diagnostic but no current consumer for the data. Defer until there is a calibration UI. |

---

## Open Questions

The following items are not yet addressed in this analysis and should be
investigated before committing to the full execution plan:

### End-to-end latency budget

The pipeline has multiple queuing stages: CPAL callback → SPSC ring → drain
thread (5 ms poll) → rubato resampler → mpsc(100) → actor mpsc(256) →
orchestrator → polyphase FIR → Vosk. The total worst-case latency from
microphone to first recognition result has not been estimated. For a VR
flight-sim application with PTT radio comms, perceived responsiveness matters.
A latency budget should be established before the drain-thread and resampling
refactors (steps 6–7) to ensure changes don't regress end-to-end timing.

### Cascading backpressure — prerequisite gate for step 7

If Vosk is slow, chunks queue in the actor's mpsc(256) channel while the drain
thread keeps sending via mpsc(100). What happens when both channels saturate
simultaneously? The analysis tracks drops at the SPSC boundary (W7 / step 3)
and the drain-tx boundary separately but never considers the cascading failure
mode where backpressure from Vosk propagates upstream through both channels.

With the dual-resampling change (step 7), there will be **three** independent
branch points that can saturate: SPSC → 24 kHz drain, SPSC → 16 kHz drain, and
actor mpsc. A formal backpressure model covering all three branches must be
documented as a **prerequisite** before step 7 implementation begins. This is
not an optional investigation — it is a blocking gate for step 7.
