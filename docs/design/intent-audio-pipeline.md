# Intent Recognition & Audio Pipeline — Architecture Review

**Date:** 2026-03-01
**Scope:** `src/core/speech/`, `src/core/intents/`, `src/ui-desktop/ptt/`, `src/ui-desktop/audio/`, `src/ui-desktop/wiring.rs`, `agent-service/src/` (audio/voice paths)
**Codebase size:** ~49 files, ~18,600 lines across these modules

---

## 1. Architecture Overview

The pipeline follows a layered data-flow architecture with clear directionality:

```
┌──────────────────────────────────────────────────────────────────────┐
│                UI-DESKTOP LAYER (Tauri shell)                       │
│  AudioCapture (cpal) ──► BridgeClient ──► Agent WS (optional)      │
│  PttHandler ──► PttEventLoop ──► SpeechHandle.press/release         │
│  SfxBank / AudioMixer ──► output                                    │
│  UxEventSink ──► Tauri frontend events                              │
└─────────────────────────────┬────────────────────────────────────────┘
                              │
┌─────────────────────────────▼────────────────────────────────────────┐
│                CORE LAYER (naval-aviation-core)                      │
│  SpeechHandle (actor) ──► RecognitionOrchestrator                    │
│    ├─► VoskInProcess (RecognizerBackend)                             │
│    ├─► SessionFinalizer ──► UniversalResolver / IntentCatalog        │
│    └─► AgentAudioRouter (fallback)                                   │
│  PttDispatcher ──► dispatch_tool_request() ──► IntentExecutor trait  │
│  GrammarManager / RecipientResolver / CommandParser                  │
└──────────────────────────────────────────────────────────────────────┘
```

**Data flow:** PTT press → audio capture (cpal) → dual-rate drain (24 kHz + 16 kHz) → SpeechHandle actor → Orchestrator → Vosk → Finalizer → Resolver → PttDispatcher → CoreRuntime.execute()

### Strengths

1. **Trait-based pluggability.** `RecognizerBackend`, `IntentExecutor`, `AudioSource`, and `UxEventSink` are trait boundaries that enable full mock substitution. This is the single strongest architectural decision in the pipeline — it makes the speech core testable without Vosk, audio hardware, or Tauri.

2. **Actor isolation.** `SpeechHandle` owns a dedicated OS thread running a single-threaded tokio runtime. This ensures Vosk's non-Send FFI calls never touch the main tokio executor. The `ControlCommand` enum provides a clean command protocol with oneshot reply channels.

3. **Separation of orchestration from finalization.** The `SessionFinalizer` is a short-lived borrowed-context struct, keeping the orchestrator focused on session lifecycle (start/audio/partial/release) while finalization handles the recognizer result → intent resolution transform.

4. **Two-stage parameterized recognition.** The `RecognitionStage` state machine (`Command → AwaitingSwap → Parameter`) enables mid-utterance grammar swaps for frequencies/headings — a non-trivial capability that's cleanly modeled.

5. **Lock ordering discipline.** The `PttDispatcher` documents and enforces lock ordering (world_model read → drop → core_runtime write). This prevents deadlocks in the async dispatch path.

6. **Contract-first design.** `ToolRequest`/`ToolResponse`/`OverlayPayload` are defined in `contracts/` with JSON schemas, keeping the IPC surface verifiable.

---

## 2. Flexibility Assessment

### What's Flexible

| Area | Mechanism | Rating |
|------|-----------|--------|
| Recognition engine swap | `RecognizerBackend` trait | Excellent |
| Intent catalog | JSON-file-driven, hot-loadable per recipient class | Excellent |
| Grammar construction | `GrammarManager` + `GrammarTokens` + dynamic radio session grammars | Good |
| Addressing policy | `AddressingPolicy` per `RecipientClass` — defines policies AND evaluates them (template resolution, explicit-recipient, sender filtering) | Excellent |
| Fallback path | `AgentAudioRouter` toggleable, sender decoupled via mpsc | Good |
| Audio source | `AudioSource` trait abstracts capture | Good |
| UX event emission | `UxEventSink` trait decouples from Tauri | Good |

### What's Less Flexible

1. **Vosk-specific assumptions leak across the stack.** `SessionConfig.grammar_json` is a Vosk-format JSON string. The `swap_grammar` API takes a Vosk grammar string. The `partial_result` polling pattern is Vosk's streaming API. If a future backend (Whisper, cloud STT) used a different grammar format or didn't support partial results, the interface would need reshaping.

   *Recommendation:* The `RecognizerBackend` trait already isolates callers from the backend. A backend-agnostic grammar descriptor is **premature** without a second grammar consumer — if Whisper is ever added, grammar format is the easy part; the hard part is streaming vs. batch API differences. Accept the Vosk-specific coupling for now; the trait seam is the correct future extension point.

2. **Single recognizer backend per session.** The orchestrator holds `Box<dyn RecognizerBackend>`. There's no mechanism for running two backends in parallel (e.g., local Vosk + cloud STT for confidence comparison). The fallback path is sequential (Vosk first → agent audio on failure), not concurrent.

   *Status: Acceptable (YAGNI).* Vosk runs locally at ~10 ms/chunk; cloud STT adds 200 ms+. Running them concurrently doesn't help — local results always arrive first in latency-critical scenarios. The `RecognizerBackend` trait already provides the seam for a future swap. No action needed.

3. **PTT event loop is monolithic.** `handle_ptt_pressed` and `handle_ptt_released` in `event_loop.rs` are ~200-line async functions that handle audio capture, bridge streaming, speech session start, context resolution, and UX events. The actual complexity centers on three areas: (1) audio capture lifecycle, (2) context resolution + session start, (3) result → dispatch → overlay. Some listed sub-concerns (SFX playback, `ActiveTx` watch send, UX emission) are single-line delegations, not independent responsibilities.

   *Done (Phase 1 + 2):* Phase 1 encapsulated 5 loose mutable state variables into `PttMutableState` with `#[derive(Default)]` and reduced handler signatures (7→3 pressed, 6→4 released). Phase 2 introduced a `PttSession` struct grouping the 3 per-session fields (`partials_task`, `backpressure_task`, `ptt_session_state`) into a single `Option<PttSession>`, so `PttMutableState` now has 3 fields (1 session + 2 cross-session rate limiters). Leak guard on press is a single `.take()` that aborts both tasks. Release cleanup aborts via `&self` reference and defers `.take()` to session-end emission. ~18 test assertion sites updated. The remaining code-organization frontier is sub-method extraction of the three core areas within the press/release handlers.

4. **`RadioContext` is resolved twice on press/release.** The event loop reads the WorldModel on press to start the Vosk session, then reads it again on release for dispatch. If radio state changes mid-PTT (frequency swap during transmission), the two contexts may diverge.

   *Assessment: The double-resolution may be intentional.* Press-time context serves grammar selection; release-time context serves dispatch routing. If the pilot switches frequency mid-PTT, the dispatch should route to the *current* frequency (what the recipient hears on), not the stale press-time state. This needs domain analysis before changing — a premature "fix" could mis-route commands.

---

## 3. Testability Assessment

### Test Infrastructure Quality: **Strong with critical blind spots at the reliability boundary**

The test infrastructure is well-developed for the core pipeline, but the two hardware-adjacent leaf nodes most likely to fail in production (VoskInProcess, AudioCapture) lack adequate unit tests:

| Component | Test Mechanism | Coverage |
|-----------|---------------|----------|
| `RecognizerBackend` | `MockBackend`, `CapturingBackend`, `ConfigurableBackend`, `SlowBackend` | Full behavioral mock suite |
| `IntentExecutor` | `MockIntentExecutor` | Captures dispatched requests |
| `AudioSource` | `MockAudioSource` (in event_loop_tests) | Full capture mock |
| `UxEventSink` | `CollectingEventSink` | Captures all emitted events |
| `SpeechHandle` | `make_speech_handle*` factories | Parameterized construction |
| `IntentCatalog` | `load_test_catalog*` factories (temp-dir JSON) | Isolated catalogs |
| `SessionFinalizer` | `FinalizerHarness` | Borrowed-context test wrapper |
| `PttDispatcher` | Direct unit tests with real `CoreRuntime` | Behavioral dispatch |
| Orchestrator | ~1,132 lines of tests (`orchestrator_tests.rs`) | Comprehensive |
| Event Loop | ~1,412 lines of tests (`event_loop_tests.rs`) | Full press/release flow |
| Integration | ~1,049 lines (`integration_tests.rs`, `#[ignore]` by default) | Real Vosk path |

### Testability Strengths

1. **Trait seams at every boundary.** Every external dependency (audio, recognizer, executor, UX events) has a trait interface with mock implementations. Tests can control exactly what each collaborator returns.

2. **Deterministic async testing.** Tests use `tokio::test(flavor = "current_thread")` to match the actor's runtime flavor, eliminating non-determinism from thread scheduling.

3. **Test helpers are shared.** `test_helpers.rs` (486 lines) provides reusable factories (`make_speech_handle`, mock backends, catalog factories) used across actor, orchestrator, finalizer, and event loop tests.

4. **Test isolation.** Catalog factories create temp directories with minimal JSON definitions, avoiding dependence on the full `intent_definitions/` directory for unit tests. Integration tests separately use the real directory.

### Testability Gaps

1. ~~**`VoskInProcess` is only testable via integration tests.**~~ — **Done.** `RestartState` extracted to standalone `circuit_breaker.rs` module with 5 unit tests. Worker factory injection (`WorkerFactory` closure) enables `try_restart()` testing without Vosk DLL — 12 integration tests cover circuit breaker open/closed transitions, worker crash recovery, retry consolidation, concurrent restart serialization, and Drop behavior. The `send_with_restart()` helper deduplicates the 5 async retry paths.

2. ~~**`AudioCapture` drain thread is undertested.**~~ — **Done.** `DrainPipeline` struct extracted from the drain thread closure, owning both resamplers, carry-over buffers, and accumulators. `process_raw(&mut self, raw: &[f32], ptt_active: bool) -> DrainOutput` is a pure function of (state, input, PTT) → output, enabling hardware-free testing. Flush-flag mechanism (`AtomicBool`) syncs internal accumulators to `Arc<Mutex>` on PTT release edge for `on_ptt_release()` backward compatibility. 13 new `drain_pipeline_*` tests cover: carry-over correctness (single + multi-iteration), dual-rate output, PTT gating, accumulator clearing, preroll independence, exact chunk sizes, empty/single-sample edge cases, identity passthrough, PTT mid-stream press, large input chunking, and rapid PTT cycling. All 45 capture tests pass (32 existing + 13 new), zero clippy warnings.

3. **`CommandParser` tests are inline but limited.** The 745-line parser has tests, but the greedy left-to-right parsing algorithm has corner cases around overlapping recipient/sender tokens, ambiguous cue words, and multi-word callsigns that would benefit from more adversarial test cases.

4. **No property-based or fuzz testing.** Given that the grammar/parser/resolver pipeline processes arbitrary human speech transcripts, property-based testing (e.g., `proptest` or `quickcheck`) would be valuable for finding edge cases in:
   - `normalize_grammar_phrase()`
   - `parse_command()`
   - `resolve()` in `UniversalResolver`
   - `callsigns_equivalent()` / `consume_spoken_suffix()`

---

## 4. Roles & Responsibilities (RnR)

### Well-Defined Boundaries

| Component | Single Responsibility | Clean? |
|-----------|----------------------|--------|
| `SpeechHandle` | Actor facade — press/release/push_audio/test commands | **Yes** |
| `RecognitionOrchestrator` | Session lifecycle, VAD ingest, partial polling + stage machine, grammar swap, all-silence detection, metrics, fallback routing | **Mixed** — 7 concerns in ~434 lines |
| `SessionFinalizer` | Recognizer outcome → RecognitionResult mapping | **Yes** |
| `UniversalResolver` | Transcript → (RecipientClass, IntentId) resolution | **Yes** |
| `RecipientResolver` | Spoken token → RecipientClass lookup | **Yes** |
| `CommandParser` | Transcript → StructuredCommand deterministic parse | **Yes** |
| `PttDispatcher` | RecognitionResult → ToolRequest → IntentExecutor | **Yes** |
| `IntentCatalog` | JSON definition loading + phrase→intent resolution | **Yes** |
| `GrammarManager` | Grammar phrase construction + caching | **Yes** |
| `VoskInProcess` | RecognizerBackend impl with OS-thread isolation | **Yes** |
| `PttHandler` | Joystick button → PttEvent state machine | **Yes** |
| `event_loop.rs` | PTT press/release orchestration across 3 core areas | **No** — see RnR Concerns below |

### RnR Concerns

1. **`event_loop.rs` orchestrates too many concerns.** The actual complexity centers on three areas:
   - Audio capture lifecycle (start/stop/preroll/drain)
   - Context resolution + session start (WorldModel queries, SpeechHandle delegation)
   - Result → dispatch → overlay (PttDispatcher, UX event emission)

   Some sub-concerns are trivially delegated (SFX playback = 2 lines, ActiveTx = `watch::send()`, UX emission = `emit_recognition_ux_events()`), but the three core areas in two ~200-line functions remain the primary complexity hotspot.

   *Done (Phase 1 + 2):* Phase 1 encapsulated mutable state into `PttMutableState` (5 fields, `#[derive(Default)]`), reduced handler params (7→3 pressed, 6→4 released), and removed ~114 lines of test boilerplate across 19 tests. Phase 2 introduced `PttSession` struct owning per-session state (`session_state`, `channel`, `ptt_start_ms`, `partials_task`, `backpressure_task`), reducing `PttMutableState` to 3 fields. Leak guard, release cleanup, and session-end emission all operate on `Option<PttSession>` atomically. ~18 test assertion sites updated; 27/27 tests pass.

   *Remaining:* Sub-method extraction of the three core areas within press/release handlers is a further code-organization improvement.

   *Note on `AudioCapture` drain thread:* The drain thread's core processing logic has been extracted into `DrainPipeline` (pure-computation struct with `process_raw()` method), tested by 13 unit tests. The drain thread closure now only handles SPSC drain, stop flag, park/unpark, flush-flag sync, and side-effectful dispatch (~60 lines).

2. **`RecognitionOrchestrator` vs `SpeechHandle` actor — overlapping lifecycle concerns.** The actor manages session timeouts, the `session_active` AtomicBool, and partial forwarding. The orchestrator manages session start/audio/release. The boundary is somewhat blurred:
   - Actor decides _when_ to start (press command) → calls orchestrator's `on_ptt_start_async`
   - Actor decides _when_ to release (release command or timeout) → calls orchestrator's `on_ptt_release_async`  
   - Actor forwards 16 kHz and 24 kHz audio → orchestrator pushes to backend

   The orchestrator is stateful (owns `active_session`) but doesn't control its own lifecycle — the actor does. This is an intentional design (actor owns the thread, orchestrator owns the algorithm), but it means reasoning about session state requires reading both files.

   *Recommendation:* Document the actor↔orchestrator contract more explicitly. Consider whether `session_active` should be owned by the orchestrator (returning a bool from `on_ptt_start_async` / `on_ptt_release_async`) rather than being a parallel AtomicBool in the actor.

3. ~~**`radio_session.rs` has dual responsibilities.**~~ It builds `RadioSessionStartConfig` (grammar + parser config) _and_ contained inline addressing policy interpretation logic (template resolution, explicit-recipient evaluation, sender-prefix filtering).

   *Done:* Three policy evaluation methods extracted from `radio_session.rs` to `AddressingPolicy` in `addressing_policy.rs`: `resolve_templates()`, `requires_explicit_recipient()`, `effective_sender_tokens()`. `radio_session.rs` no longer imports `PrefixRequirement`, `SenderPrefixRule`, or `UtteranceTemplate` — it delegates all policy interpretation to `AddressingPolicy` methods. 12 new unit tests cover template resolution (including `Forbidden` prefix and zero-recipient edge cases), explicit-recipient evaluation, and sender filtering. Net −36 lines in `radio_session.rs`. All 14 existing radio_session tests + 21 addressing_policy tests pass, clippy clean.

4. ~~**`wiring.rs` constructor is 200+ lines.**~~ `RuntimeWiring::new()` constructs every subsystem in a specific order. This is inherent complexity (many subsystems, many Arc clones), but it's a fragile initialization sequence.

   *Done:* 7-phase dependency DAG documented in the `RuntimeWiring::new()` doc comment and `architecture.md § RuntimeWiring Initialization Dependency Graph`. Phase labels (`Phase 1` through `Phase 7`) added to constructor body comments. Invariants enumerate cross-phase ordering constraints. No builder pattern added — the constructor runs exactly once at startup; documentation is the correct tool, not abstraction.

---

## 5. Risk Areas

| Risk | Severity | Mitigation |
|------|----------|------------|
| ~~Vosk DLL not in PATH causes silent recognition failure~~ | ~~High~~ | ~~Done — [vosk-health-check.md](vosk-health-check.md). Startup pre-flight + FFI health probe in `RuntimeWiring::new()`, error overlay + SFX in `wire_tauri()`, rate-limited PTT error feedback.~~ |
| ~~Audio chunk drops under load without pilot feedback~~ | ~~High~~ | ~~Done — `run_backpressure_monitor()` polls drop counters every 200 ms, triggers three-channel feedback (VR overlay Warning + desktop overlay + error SFX) when ≥5 chunks (100 ms) drop in a polling interval. Rate-limited to one alert per 10 s. `AudioBackpressurePayload` UX event + `PttSessionEndPayload` drop counts for diagnostics. Phase 2 (Vosk discontinuity signaling) and Phase 3 (adaptive thresholds) deferred.~~ |
| **20-second timeout UX gap** | **High** | When timeout fires, `partial_tx` is cleared to `None`, so the VR overlay goes blank mid-sentence with no visual feedback explaining why. The hardcoded `Duration::from_secs(20)` in `wiring.rs` is not configurable. **Needs timeout UX feedback and configurable duration.** |
| **Thread scheduling under game load** | **Medium** | Drain thread uses `park_timeout(Duration::from_millis(5))` as fallback wake. DCS World is CPU-intensive; the OS scheduler may not wake the drain thread within 5 ms under high draw-call load, adding latency jitter to the audio pipeline. |
| Double-finalization on timeout race | Low | AtomicBool swap guard on single-threaded runtime. Well-documented safety comment |
| Agent fallback latency | Low | Fire-and-forget via mpsc. Agent Service WS connect is async/non-blocking |
| Grammar explosion with many recipients | Medium | Dynamic grammar generates O(recipients × phrases × templates) entries. Could hit Vosk limits with 10+ recipients |
| `WorldModel` read lock contention during PTT | Low | Short-lived reads, documented lock ordering |

### Cross-Cutting Risk Concerns

1. ~~**No end-to-end latency budget.**~~ — **Done.** Release-to-completion latency instrumented with `Instant`-based sub-hop timing in `handle_ptt_released()` (release overhead, Vosk finalize, dispatch, UX emit). `SessionMetrics.finalization_duration` captures core-layer finalization time. Two-tier budget: `LATENCY_BUDGET_MS` (200 ms) / `LATENCY_CRITICAL_MS` (500 ms) with tiered logging (info/warn/error). Latency surfaced to frontend via `PttSessionEndPayload.releaseToCompletionMs` + `latencyBudgetExceeded`.

2. **4-thread concurrency model under-analyzed.** Main tokio runtime, speech actor thread, drain thread, cpal callback thread — only `PttDispatcher` lock ordering is analyzed. Mixed mutex types (`parking_lot::Mutex` vs `std::sync::Mutex` vs `tokio::Mutex/RwLock`) have different panic semantics across thread boundaries. Verify `parking_lot::Mutex` is never held across `.await` points.

3. **End-to-end failure trace.** When Vosk crashes mid-session: actor returns `Error` → dispatcher maps to `DispatchOutcome::Error` → overlay shows `[Error] <msg>` for ~3 seconds → disappears. In VR, a transient text overlay may be insufficient error feedback — consider an error SFX.

4. **Agent Service coverage is superficial.** Listed in scope but never analyzed. The Rust `AgentAudioSender` → TypeScript `audio-ws.ts` handoff is a contract boundary that deserves scrutiny. How do Grok results feed back into Rust dispatch? Contract validation between Rust ↔ Agent Service is missing.

5. **Graceful shutdown unanalyzed.** Mid-session teardown safety, Vosk FFI resource freeing, and circuit breaker state leaking across restarts are unaddressed.

---

## 6. Recommendations Summary

### High Priority (Operational Reliability)

1. ~~**Startup Vosk health check + error UX path**~~ — **Done.** Implemented in [vosk-health-check.md](vosk-health-check.md) (Phase 1). Pre-flight filesystem validation, FFI health probe with 5 s timeout, startup error overlay + SFX, and rate-limited PTT error feedback.

2. ~~**Bounded audio buffer with backpressure feedback**~~ — **Done.** `run_backpressure_monitor()` polls `AtomicU32` drop counters every 200 ms, triggers VR overlay + desktop overlay + error SFX when ≥5 chunks drop per interval. Rate-limited to 1 alert/10 s. New `AudioBackpressurePayload` UX event (delta-primary), drop counts in `PttSessionEndPayload`. 7 new tests (27 total in event_loop). Phase 2 (Vosk discontinuity signaling) and Phase 3 (adaptive thresholds) are deferred refinements — they do not block other recommendations.

3. ~~**Extract + test `VoskInProcess` circuit breaker**~~ — **Done.** `RestartState` extracted to `circuit_breaker.rs` with 5 unit tests. `WorkerFactory` closure injection makes `try_restart()` testable without Vosk DLL. 12 worker tests cover crash recovery, circuit breaker exhaustion, retry consolidation via `send_with_restart()`, concurrent restart serialization, and Drop behavior. `push_audio` retains hand-written `try_send` path to avoid hot-path `AudioChunk` clones.

### Medium Priority

4. ~~**End-to-end latency measurement + budget**~~ — **Done.** `Instant`-based sub-hop timing in `handle_ptt_released()` with differential breakdown (release_overhead, vosk_finalize, dispatch, ux_emit). `finalization_duration` added to `SessionMetrics`. Two-tier budget constants (`LATENCY_BUDGET_MS` = 200 ms, `LATENCY_CRITICAL_MS` = 500 ms) with tiered log levels. `releaseToCompletionMs` + `latencyBudgetExceeded` fields in `PttSessionEndPayload` and contract schema. 6 new tests.

5. ~~**`PttSession` refactor for `event_loop.rs`**~~ — **Done (Phase 1 + 2).** Phase 1: `PttMutableState` struct encapsulates 5 mutable state variables with `#[derive(Default)]`. Handler signatures simplified (7→3 pressed, 6→4 released). 19 tests updated, ~124 net lines removed. Phase 2: `PttSession` struct groups per-session state (`session_state`, `channel`, `ptt_start_ms`, `partials_task`, `backpressure_task`) into `Option<PttSession>`, reducing `PttMutableState` to 3 fields. Atomic leak guard on press, abort-via-ref on release, ~18 test assertion sites updated. 27/27 tests pass, clippy clean. Remaining frontier: sub-method extraction within press/release handlers.

6. ~~**`AudioCapture` drain-thread unit tests**~~ — **Done.** `DrainPipeline` struct extracted from drain thread closure; `process_raw()` returns `DrainOutput` (preroll + chunks) without side effects. Flush-flag `AtomicBool` preserves `on_ptt_release()` tail-sample contract. 13 new tests cover carry-over, dual-rate, PTT gating, chunking, and edge cases. Park/unpark timing excluded (OS threading concern, not testable via pure struct). Backpressure structurally eliminated from `DrainPipeline` — `DrainOutput` returns `Vec<Vec<i16>>` for caller dispatch.

### Low Priority

7. **Document actor↔orchestrator lifecycle contract** — formalize which component owns session state vs. session timing.

8. ~~**Document `wiring.rs` dependency graph**~~ — **Done.** 7-phase DAG documented in `RuntimeWiring::new()` doc comment (inline with code) and `architecture.md § RuntimeWiring Initialization Dependency Graph`. Phase labels added to constructor body comments. Invariants enumerate cross-phase ordering constraints.

### Deferred / Not Recommended

- **~~Grammar enum abstraction~~** — premature without a second grammar consumer. The `RecognizerBackend` trait is the correct extension point.
- **~~`Vec<Box<dyn RecognizerBackend>>`~~** — YAGNI. Local Vosk always wins on latency vs. cloud STT; the sequential fallback is correct for this domain.
- **~~Builder pattern for `RuntimeWiring`~~** — adds indirection for a linear, run-once construction path. Document, don't abstract.
- **~~Capture `RadioContext` once on press~~** — may be incorrect for the domain. Press-time context serves grammar selection; release-time context serves dispatch routing to the *current* frequency.

---

## 7. Overall Assessment

The intent recognition and audio pipeline is **well-architected at the core**, with trait-based boundaries, actor isolation, and a comprehensive test infrastructure (~3,700 lines across 4 test files) that provide good behavioral coverage of the main paths.

However, the architecture has a **systematic bias toward code-cleanliness over operational reliability**. The highest-priority improvements are not structural refactors but operational safety nets for a system where the pilot can't alt-tab to a log file:

1. ~~**Silent Vosk failure**~~ — **Resolved.** Startup health check + error overlay/SFX implemented ([vosk-health-check.md](vosk-health-check.md)).
2. ~~**Silent audio chunk drops**~~ — **Resolved.** Backpressure monitor with three-channel pilot feedback implemented. Phase 2 (Vosk discontinuity signaling) and Phase 3 (adaptive thresholds) are deferred refinements that do not block other recommendations — they are optimizations atop the now-functional feedback loop.
3. ~~**Untestable crash-recovery**~~ — **Resolved.** `RestartState` extracted to `circuit_breaker.rs` (5 unit tests), `WorkerFactory` injection enables `try_restart()` testing without Vosk DLL (12 worker tests), `send_with_restart()` deduplicates retry logic across 5 async methods.
4. ~~**No latency measurement**~~ — **Resolved.** Release-to-completion latency instrumented with `Instant`-based sub-hop timing (4 hops), two-tier budget (200/500 ms), tiered logging, and latency surfaced to frontend via `PttSessionEndPayload`.

Secondary improvements include the PTT event loop's orchestration complexity (3 core concerns across ~200-line functions — mutable state encapsulated in `PttMutableState`, per-session state grouped into `PttSession` struct, sub-method extraction of the three core areas remains) and the `RecognitionOrchestrator`'s 7 internal concerns, though these are code-organization issues rather than reliability risks.

The test infrastructure is strong for the mockable core pipeline. The previous **critical blind spot at the VoskInProcess reliability boundary** has been closed — crash recovery, circuit breaker transitions, and retry logic are now covered by 17 tests (5 circuit_breaker + 12 worker) that run without the Vosk DLL. The previous **`AudioCapture` drain thread gap** has been closed — `DrainPipeline` extraction enables 13 hardware-free unit tests covering carry-over, dual-rate resampling, PTT gating, chunking, and edge cases.
