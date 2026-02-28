# Intent Recognition & Audio Pipeline — Final Review

> Consolidated from initial review, architect challenge, and critic analysis.
> Reviewed: 2026-02-28

---

## Executive Summary

The intent recognition and audio pipeline is **architecturally sound** with clean trait
boundaries (`RecognizerBackend`, `IntentExecutor`, `AddressingPolicy`), well-designed
data-driven intent definitions, and strong core-vs-UI separation. The initial review
correctly identified these strengths but **overstated complexity concerns** by counting
test code as production code and **missed critical operational risks** (zero tests in
the PTT event loop, latency budget analysis, error recovery gaps, VAD robustness).

The highest-leverage improvement is extracting an `AudioSource` trait to enable
deterministic integration testing. Structural refactoring of the orchestrator and
radio session module is **not warranted** — both are well-decomposed internally when
measured by production code alone.

---

## 1. Architecture

### Pipeline Layers

| Layer | Key Components | Files |
|-------|---------------|-------|
| **Input** | `AudioCapture`, `PttHandler`, joystick listener | `audio/capture.rs`, `ptt/` |
| **Session Lifecycle** | `SpeechHandle` (actor), `RecognitionOrchestrator` | `actor.rs`, `orchestrator.rs` |
| **Recognition & Resolution** | `VoskInProcess`, `CommandParser`, `UniversalResolver`, `SessionFinalizer` | `worker.rs`, `command_parser.rs`, `universal_resolver.rs`, `finalizer.rs` |
| **Dispatch** | `PttDispatcher`, `dispatch_tool_request()`, `IntentExecutor` trait | `ptt_dispatcher.rs`, `dispatch.rs` |

> **Correction (architect):** `VoskInProcess` is an adapter implementing `RecognizerBackend`,
> not a domain component. It belongs logically below the trait boundary, not alongside
> `CommandParser` and `UniversalResolver`.

### Verified File Metrics

The initial review quoted total file lines (including inline tests) as production
complexity. Actual production-vs-test splits:

| File | Total | Production | Tests | Test Count |
|------|------:|----------:|---------:|----------:|
| `orchestrator.rs` | 1,697 | **428** | 1,269 | 33 |
| `actor.rs` | 846 | **437** | 409 | 12 |
| `radio_session.rs` | 912 | **383** | 529 | 13 |
| `event_loop.rs` | 574 | **574** | 0 | **0** |
| `capture.rs` | 1,075 | **722** | 353 | — |
| `worker.rs` | 712 | **514** | 198 | — |
| `command_parser.rs` | 834 | **721** | 113 | 45 |
| `finalizer.rs` | 623 | **209** | 414 | — |
| `session_state.rs` | 601 | **284** | 317 | — |
| `ptt_dispatcher.rs` | 581 | **147** | 434 | — |
| `dispatch.rs` | 254 | **65** | 189 | — |
| `test_helpers.rs` | 484 | **484** | — | — |
| `vad.rs` | 298 | **142** | 156 | — |
| `metrics.rs` | 150 | **150** | — | — |

### Confirmed Strengths

- **Dual-path audio** (capture.rs): CPAL callback → lock-free SPSC ring →
  drain thread → two `AudioResampler` instances producing 24 kHz and 16 kHz
  simultaneously. The `thread::park` / `park_timeout(5ms)` wakeup strategy
  avoids busy-waiting while keeping latency low.

- **Three `SessionMode` variants**: `PerClass`, `Universal`, `Structured` —
  correctly verified at orchestrator.rs L20-L57.

- **Two-stage `RecognitionStage`**: `Command` → `AwaitingSwap` → `Parameter` —
  verified in session_state.rs. Enables parameterized intents with grammar
  swapping mid-session.

- **Clean session finalization**: `SessionFinalizer<'a>` borrows from the
  orchestrator (verified at finalizer.rs L41-L51), avoiding ownership issues.

- **`SessionMetrics` extraction** (missed by initial review): The orchestrator
  uses `SessionMetrics::capture(&session)` before destructuring and
  `pending.finalize(outcome, timed_out)` after — a clean separation worth
  crediting.

- **Single-threaded actor runtime** (missed by initial review): The actor
  uses `Builder::new_current_thread()`, making `tokio::select!` arms mutually
  exclusive. This is a **deliberate design decision** that simplifies reasoning
  about the `session_active` AtomicBool and prevents double-finalization races.
  The timeout arm at actor.rs L399-L418 has extensive comments explaining this
  invariant.

### Revised Concerns

#### Orchestrator Complexity — Overstated

The initial review called orchestrator.rs "1,698 lines" and "overloaded." With tests
extracted, the production code is **428 lines** comprising:

- `new()` / `with_resolver()` constructors (~30 lines)
- `on_ptt_start_async()` + `start_session_internal()` (~45 lines)
- `on_audio_chunk_24k_only()` (~8 lines)
- `on_audio_chunk_16k_async()` (~30 lines)
- `on_ptt_release_async()` (~90 lines, linear flow)
- `check_partial_result()` (~65 lines, state-machine advancement)
- `drop_active_session()` (~10 lines)
- Accessors and setters (~30 lines)

The listed "8 responsibilities" are misleading — VAD delegation, partial-result
polling, and metrics capture are one-liner delegations to `ActiveSession`,
`SessionFinalizer`, and `SessionMetrics`. The orchestrator is a **thin coordinator**,
which is what an orchestrator should be.

**Verdict:** No structural refactoring needed. Extracting `AudioIngest` would
create a coordination problem (shared `backend` + `active_session` ownership) for
~38 lines of audio handling. If readability is a concern, extract the 1,269 lines
of tests into `orchestrator_tests.rs` — zero-risk, zero-production-change.

#### Actor Density — Overstated

The initial review claimed `run_actor` is "580+ lines." It is actually **172 lines**
(L263-L435) with a `tokio::select!` containing **4 arms** (commands, 24k audio,
16k audio, timeout). The 6 command variants are handled inside a single `match`
within one arm — this is standard actor pattern, not excessive.

**Verdict:** No structural change needed. The actor is well-sized for its role.

#### radio_session.rs — Correctly Factored Internally

The initial review said "`build_radio_session_start_config` does too much." The
actual public function is **~60 lines** that delegates to 12 focused private helpers:
`collect_candidate_classes`, `build_prefix_class_map`, `build_recipient_prefixes`,
`build_sender_prefixes`, `build_class_grammar_phrases`, `dedupe_preserve_order`,
`resolve_prefix_class`, `build_require_explicit_recipient`, and others.

**Verdict:** Module is already well-factored. A targeted extraction of prefix
resolution logic (`build_prefix_class_map`, `resolve_prefix_class`,
`build_recipient_prefixes`) into `prefix_resolver.rs` would improve testability
of the most edge-case-prone helpers, but is optional.

---

## 2. Flexibility

### Confirmed Strengths

- **`RecognizerBackend` trait** — 5-method async trait with clear sequencing
  semantics. Well-suited for backend swaps.

- **`IntentExecutor` trait** — Cleanly decouples speech pipeline from
  `CoreRuntime`. `CapturingExecutor` mock proves the design.

- **Data-driven intent catalog** — JSON files with `IntentCatalog::load()`.
  No code changes needed to add intents.

- **`AddressingPolicy` per class** — Different utterance shapes per recipient
  type. Data-oriented and extensible.

- **`CommandParserConfig` injection** — Zero hardcoded tokens. Fully
  configuration-driven parser.

### Revised Concerns

#### Vosk Coupling — Not a Defect

The initial review flagged Vosk assumptions as a flexibility concern. Both
architect and critic agree: **grammar-constrained recognition is a deliberate
design choice**, not a limitation. In a cockpit with engine noise, wind noise,
and radio chatter, free-form recognition would produce garbage. Vosk's constrained
grammars are why recognition works at all in this environment.

`SessionMode::Universal` already provides less-constrained recognition.
Adding `RecognitionMode::{Grammar, FreeForm}` would be premature abstraction
for a non-existent backend.

**If a free-form backend is needed later:** The architect recommends a
`BackendCapabilities` query where backends declare their features, rather
than callers specifying mode at session start. This preserves the clean
trait boundary.

#### RecipientResolver Runtime Injection — Already Handled

The initial review claimed no runtime injection path exists. This is inaccurate:

- `RecipientResolver::load(dir)` returns `Result` (the production path, used
  in wiring.rs). The panicking `new()` is a convenience method, not used in
  production.
- `RecipientResolver::try_new()` also returns `Result`.
- `RecipientResolver::from_maps()` enables in-memory construction for tests.
- **Runtime callsigns are injected per-session** via
  `RadioContext.recipients_on_frequency` → `build_radio_session_start_config`.
  The grammar and parser config are rebuilt dynamically on every PTT press
  using the current world-model state.

**Verdict:** No change needed. The per-session reconstruction pattern is
correct and already handles dynamic callsigns.

#### Grammar–Context Coupling — Mitigated

The initial review called `build_radio_session_start_config` a 900-line function.
It is **~60 lines** delegating to 12 helpers. Adding a new addressing shape
requires adding a new `AddressingPolicy` variant and possibly a new helper
function — not modifying a monolithic function.

**Verdict:** Low-priority concern. The internal decomposition is adequate.

---

## 3. Testability

### Confirmed Strengths

- **Orchestrator test infrastructure is comprehensive** — 33 tests using
  `MockBackend`, `CapturingBackend`, `ConfigurableBackend`, `SlowBackend`
  (all in test_helpers.rs, 484 lines). `make_orchestrator()` helper and
  `OrchestratorTestExt` trait provide clean test construction and synchronous
  wrappers. The initial review's claim that the orchestrator is "hard to unit-test"
  is **contradicted by the evidence**.

- **`CommandParser` tests** — 45 tests, deterministic, zero side effects.

- **`PttDispatcher` tests** — Directly construct `CoreRuntime` + `WorldModel`
  without UI dependencies.

- **`VadState` tests** — Cover EMA convergence, hangover, threshold stability.

- **`RuntimeWiring::new()` without Tauri** — Testable subsystem initialization.

- **Intent Testing tab** — End-to-end Vosk pipeline via Tauri commands.

### Critical Test Gaps

#### 1. `PttEventLoop` has ZERO tests (HIGH RISK)

`event_loop.rs` is **574 lines of production code with no test module**.
This is the glue that wires audio capture, speech recognition, bridge
streaming, SFX playback, and UX event emission. Any bug here affects the
entire user experience and is only caught by manual testing.

This is the most critical testability gap in the system.

#### 2. Integration Tests Don't Run in CI

All integration tests in `integration_tests.rs` are gated behind
`#[cfg(feature = "vosk-recognition")]`, not `#[ignore]` as the initial review
stated. They don't compile at all in normal `cargo test`. The entire
Press → Audio → Recognize → Dispatch pipeline has **zero automated coverage
in CI**.

#### 3. `AudioCapture` is Hardware-Coupled

`AudioCapture` directly creates CPAL streams, SPSC rings, and drain threads.
There is no `AudioSource` trait or way to inject synthetic audio. This is
the deepest infrastructure blocker for integration testing.

#### 4. radio_session.rs Edge Cases

The 13 tests cover the main paths but don't comprehensively test:
- Multiple recipients on frequency with overlapping callsign prefixes
- Empty `recipients_on_frequency`
- ICS-to-radio transitions within a session

---

## 4. Roles & Responsibilities

### Clear Ownership (Confirmed)

| Component | Responsibility | Lines (prod) | Verdict |
|-----------|---------------|-------------:|---------|
| `AudioCapture` | Hardware audio → PCM chunks at 24/16 kHz | 722 | Clean |
| `SpeechHandle` | Actor facade: press/release/audio | 437 | Clean |
| `RecognitionOrchestrator` | Session lifecycle coordination | 428 | **Clean** (revised) |
| `SessionFinalizer` | end_session → resolve → fallback | 209 | Clean |
| `VoskInProcess` | Vosk API + circuit breaker | 514 | Clean |
| `CommandParser` | Syntactic text → `StructuredCommand` | 721 | Clean |
| `RecipientResolver` | Token → `RecipientClass` | — | Clean |
| `UniversalResolver` | Parser + resolver + catalog | 412 | Clean |
| `GrammarManager` | Grammar JSON construction + caching | — | Clean |
| `PttDispatcher` | Result → ToolRequest → IntentExecutor | 147 | Clean |
| `PttEventLoop` | PTT press/release orchestration | 574 | **Concern** |
| `IntentCatalog` | JSON loader + phrase index | — | Clean |

### PttEventLoop Responsibility Accumulation

`event_loop.rs` handles per-press:
- Audio capture start/stop and preroll
- SFX playback
- `ActiveTx` world-model updates
- `RadioContext` resolution
- Bridge WebSocket streaming (fire-and-forget connect)
- Speech actor press/release
- Partial transcript emission (spawned task)
- UX event emission
- Drain-thread drop count reporting

`handle_ptt_pressed()` is **~200 lines** of sequential operations across 6
subsystems. `handle_ptt_released()` is **~120 lines**. Both are already
extracted as standalone functions (not a monolithic loop), but the function
size and zero test coverage remain concerns.

**Recommendation:** Extract WebSocket bridge interaction into a
`BridgeSessionManager` to reduce `handle_ptt_pressed()` surface area.
More importantly, **add tests** — a coordinator extraction is only valuable
if it enables testing.

---

## 5. Missing Concerns (Identified by Architect + Critic)

### 5.1 Latency Budget — Not Analyzed

For a VR combat flight sim with PTT, end-to-end latency is critical:

| Stage | Latency |
|-------|--------:|
| Audio chunk size | 20 ms (480 samples @ 24 kHz, 320 @ 16 kHz) |
| Partial poll interval | ~80 ms (4 chunks) |
| Grammar swap stabilisation | 500 ms (session_state.rs) |
| Drain thread park/unpark | < 5 ms |
| Preroll capture | 500 ms (12,000 samples) |
| Session timeout | 20 s |

**Question:** Is the 500 ms grammar swap stabilisation window tuned or
arbitrary? In combat situations, is 80 ms partial polling granularity
sufficient for responsive feedback?

### 5.2 Error Recovery Gaps

| Failure Mode | Current Behavior | Risk |
|---|---|---|
| **`BridgeClient` chunk receiver not returned after abort** | `stop_capture()` aborts producer task → `return_chunk_receiver()` never runs → next `start_capture()` panics: "chunk receiver already taken" | **CRITICAL — confirmed crash in production** (see §5.2.1) |
| Vosk worker panic mid-recognition | Session lost, circuit breaker (max 3 restarts) | Medium — user gets no feedback |
| `AudioCapture::start()` fails | event_loop.rs logs warning and returns | **High** — PTT press silently does nothing |
| Drain thread panic | `drain_stop` never set, CPAL pushes to dead consumer | Medium — timeout saves actor |
| Agent WS connect fails | `tokio::spawn` logs warning, fallback silently unavailable | Low — Vosk-first design |
| PTT never released after timeout | Result stored in `timeout_result`, discarded if never Release'd | Low — actor cleans up |

#### 5.2.1 Confirmed Crash: "chunk receiver already taken" (stream.rs:394)

**Observed:** 2026-02-28 during live DCS testing with the launcher.

**Panic message:**
```
thread 'tokio-runtime-worker' panicked at stream.rs:394:
chunk receiver already taken
```

**Sequence:**
```
[Bridge] Marked disconnected — writer dropped      ← WS writer died
[Bridge] Not connected — initiating background WS  ← reconnect spawned
[Bridge:sid=3] Audio producer started               ← new producer spawned
thread panicked: chunk receiver already taken       ← PANIC
```

**Root cause:** `BridgeClient::stop_capture()` (stream.rs L473) calls
`handle.abort()` on the producer task. This kills the task immediately,
skipping the cleanup line `audio_capture.return_chunk_receiver(chunk_rx)`
at the end of `spawn_audio_producer()`. The `chunk_rx` (24 kHz mpsc receiver)
is a take-once resource stored in `AudioCapture` behind a `Mutex<Option<…>>`.
Once taken and not returned, `take_chunk_receiver()` returns `None` and the
`.expect()` panics.

**Race path:**
1. PTT pressed → `start_capture()` → `spawn_audio_producer()` takes `chunk_rx`
2. WS writer drops → `mark_disconnected()` logged
3. PTT released → `stop_capture()` → `handle.abort()` kills producer **before**
   `return_chunk_receiver()` runs
4. Next PTT pressed → `start_capture()` → `spawn_audio_producer()` →
   `take_chunk_receiver()` returns `None` → **panic**

**Impact:** Thread panic on `tokio-runtime-worker`. The panic does not crash
the application (Tokio catches it), but the bridge audio producer is
permanently broken for subsequent PTT sessions until app restart. Vosk
recognition continues via the separate 16 kHz path (unaffected), so the
user still gets intent dispatch, but the 24 kHz agent fallback path is dead.

**Fix approach:** Either (a) return the receiver in a `Drop` guard /
`scopeguard` so abort cannot skip cleanup, or (b) `stop_capture()` should
set `streaming=false` and `await` producer shutdown cooperatively instead
of aborting, or (c) replace `take_chunk_receiver()` pattern with a broadcast
channel or shared consumer that doesn't require exclusive ownership transfer.

**Note:** Despite the panic, the PTT session completed successfully — the
Vosk 16 kHz path and `PttDispatcher` are independent of the bridge producer.
The log shows `outcome=DispatchedStructured` and the intent
`COMMS.GROUND_POWER_ON` was executed. This confirms the review's finding
that the dual-path audio design provides resilience: the 16 kHz Vosk path
is not affected by bridge failures.

### 5.3 Memory Pressure (Bounded but Unmonitored)

| Buffer | Size (20s session) |
|--------|---:|
| `AgentAudioBuffer` (24 kHz, full session) | ~960 KB |
| SPSC ring (12,000 f32 samples) | ~48 KB |
| Preroll ring (12,000 i16 samples) | ~24 KB |
| `audio_tx` mpsc channel (256 chunks) | Variable |

All bounded. Not a risk, but worth documenting.

### 5.4 VAD Robustness

The RMS-energy VAD (vad.rs, 142 lines production) uses:
- `min_threshold = 100` (RMS)
- `ema_factor = 4.0` (noise floor tracking)

These are magic numbers. For a VR headset in a room with fans, AC, or
background gaming audio, this is potentially fragile. The test suite uses
synthetic PCM with constant amplitude, which doesn't simulate real noise
environments. Consider parameterizing thresholds and testing with recorded
VR headset audio samples.

### 5.5 Voice Data Security

The project chose Vosk for offline/privacy, but the agent fallback path
sends raw PCM over unencrypted `ws://localhost:8080/audio` WebSocket. While
localhost-only, this is worth documenting as an intentional tradeoff.

### 5.6 Single-Threaded Runtime Invariant

The timeout/release race safety depends on the actor running on
`Builder::new_current_thread()`. This invariant is documented in comments
(actor.rs L399-L418) but **not enforced by types**. If someone changes the
runtime to multi-threaded, both the timeout arm and Release command could
execute concurrently, causing double-finalization.

**Recommendation:** Add a compile-time or runtime assertion (e.g., a
`#[cfg(debug_assertions)]` check that `current_thread` is used), or document
this invariant in the module-level doc comment.

---

## 6. Prioritized Action Items

### Tier 1 — High Impact, Address Now

| # | Action | Impact | Risk | Effort |
|--:|--------|--------|------|--------|
| 1 | **Fix `BridgeClient` chunk receiver abort panic** | Confirmed production crash — `stop_capture()` aborts producer, skipping `return_chunk_receiver()`. Next PTT press panics at stream.rs:394. | None | Small |
| 2 | **Extract `AudioSource` trait from `AudioCapture`** | Unblocks deterministic integration testing of the entire PTT pipeline without hardware | None | Medium |
| 3 | **Add tests for `PttEventLoop`** | 574 lines of critical glue with zero automated coverage; extract `BridgeSessionManager` if needed to enable testing | None | Medium |
| 4 | **Handle `AudioCapture::start()` failure in event_loop.rs** | Currently fails silently — PTT press does nothing with no user feedback | None | Small |

### Tier 2 — Valuable, Schedule Soon

| # | Action | Impact | Risk | Effort |
|--:|--------|--------|------|--------|
| 5 | Extract orchestrator tests into `orchestrator_tests.rs` | Resolves "1,700-line" perception; zero production change | None | Trivial |
| 6 | Document single-threaded runtime invariant formally | Prevents future regression if runtime is changed | None | Trivial |
| 7 | Extract prefix resolution from radio_session.rs into `prefix_resolver.rs` | Most edge-case-prone logic gets independent testability | Low | Small |
| 8 | Parameterize VAD thresholds | Enable tuning for different environments without code changes | None | Small |

### Tier 3 — Optional / Deferred

| # | Action | Impact | Risk | Effort |
|--:|--------|--------|------|--------|
| 9 | Add `BackendCapabilities` query to `RecognizerBackend` trait | Prepares for future non-grammar backends | Premature abstraction | Medium |
| 10 | Enable integration tests in CI with feature flag | Requires Vosk model in CI artifacts | Build complexity | Medium |
| 11 | Centralize audio routing documentation | Dual-path wiring is correct but spread across 3 files | None | Small |

### Not Recommended (from initial review)

| Suggestion | Reason |
|---|---|
| Extract `AudioIngest` from orchestrator | Audio handling is ~38 lines; creates ownership split for no gain |
| Add `RecognitionMode::{Grammar, FreeForm}` | Premature — no FreeForm backend exists; Vosk grammars are a feature |
| `register_callsign()` on `RecipientResolver` | Runtime injection already handled per-session via `RadioContext` |
| `TestOrchestratorBuilder` | Already exists: `make_orchestrator()` + 4 mock backend variants |
| `StubRecognizerBackend` for CI | Already exists: `MockBackend`, `CapturingBackend`, `ConfigurableBackend`, `SlowBackend` |
| Centralize routing in `AudioPipeline` struct | Wired once in `RuntimeWiring::new()`; abstraction adds indirection without solving a problem |

---

## 7. What the Initial Review Got Right

- **Trait boundary analysis** — `RecognizerBackend`, `IntentExecutor`,
  `AddressingPolicy`, `CommandParser` determinism are all correctly identified
  as architectural strengths.

- **`SessionFinalizer` borrowed-context pattern** — Insightful observation
  about ownership management.

- **`RuntimeWiring::new()` Tauri independence** — Genuine architectural quality.

- **Data-driven intent catalog** — Correctly identified as well-designed and
  easily extensible.

- **`AudioSource` trait need** — The single most impactful recommendation,
  validated by both architect and critic.

## 8. What the Initial Review Got Wrong

- **Line counts included test code** — The headline "1,700-line orchestrator"
  is actually 428 lines of production code with 1,269 lines of tests (33 test
  functions). This undermined the primary complexity argument.

- **`run_actor` claimed as 580+ lines** — Actually 172 lines with 4 select
  arms. The 580 figure included `SpeechHandle` methods and helpers.

- **`build_radio_session_start_config` "does too much"** — The public function
  is ~60 lines delegating to 12 focused helpers. The module is already factored.

- **Vosk coupling flagged as a defect** — It's the correct design for
  noise-constrained VR cockpit recognition. Grammar constraints are a feature.

- **"Orchestrator is hard to unit-test"** — Contradicted by 33 existing tests
  and 4 mock backend variants.

- **"No StubRecognizerBackend"** — 4 variants already exist in test_helpers.rs.

- **Critical risks underweighted** — Zero tests in event_loop.rs, latency
  budget, error recovery, VAD robustness, and the single-threaded runtime
  invariant were missed or mentioned only in passing.
