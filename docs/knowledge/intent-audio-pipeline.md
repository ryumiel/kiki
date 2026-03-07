# Intent Recognition & Audio Pipeline — Architecture Review

**Date:** 2026-03-03 (rev 2)
**Previous:** 2026-03-02 (rev 1)
**Scope:** `crates/kiki-core/src/speech/`, `crates/kiki-core/src/intents/`, `crates/kiki-desktop/src/ptt/`, `crates/kiki-desktop/src/audio/`, `crates/kiki-desktop/src/wiring.rs`, `rio/src/` (audio/voice paths)
**Codebase footprint:** ~49 files in scope (line counts are intentionally omitted here because they drift quickly)

This review is supporting analysis for the speech and audio stack. The canonical cross-module architecture remains in [../arch/overview.md](../arch/overview.md).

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
│                CORE LAYER (kiki-core)                                │
│  SpeechHandle (actor) ──► RecognitionOrchestrator                    │
│    ├─► VoskInProcess (RecognizerBackend)                             │
│    ├─► SessionFinalizer ──► UniversalResolver / IntentCatalog        │
│    └─► AgentAudioRouter (fallback)                                   │
│  PttDispatcher ──► dispatch_tool_request() ──► IntentExecutor trait  │
│  GrammarManager / RecipientResolver / CommandParser                  │
└──────────────────────────────────────────────────────────────────────┘
```

**Data flow:** PTT press → audio capture (cpal) → dual-rate drain (24 kHz + 16 kHz) → SpeechHandle actor → Orchestrator → Vosk → Finalizer → Resolver → PttDispatcher → CoreRuntime.execute()

## Runtime Wiring Stages (Canonical)

Source of truth for canonical stage labels: `crates/kiki-desktop/src/wiring.rs`.

| Stage Label | Owner Boundary |
|---|---|
| Stage BOOTSTRAP — Runtime Bootstrap | `RuntimeWiring::new()` |
| Stage CONTEXT — Workspace and Model Context | `RuntimeWiring::new()` |
| Stage SERVICES — Independent Device and Process Services | `RuntimeWiring::new()` |
| Stage SPEECH_PIPELINE — Speech Recognition Pipeline | `RuntimeWiring::new()` |
| Stage SPEECH_HEALTH — Speech Health Gate | `RuntimeWiring::new()` |
| Stage INTEGRATION — Cross-Service Integration | `RuntimeWiring::new()` |
| Stage UI_ATTACH — UI Runtime Attachment (Tauri) | `RuntimeWiring::wire_tauri()` |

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

3. **PTT event loop refactor is complete, with residual orchestration complexity.** `event_loop.rs` is now a thin orchestrator with focused submodules under `crates/kiki-desktop/src/ptt/event_loop/`:
   - `press.rs` (press lifecycle orchestration)
   - `release.rs` (release lifecycle orchestration)
   - `session.rs` (session model + terminal transition authority)
   - `tasks.rs` (partials/backpressure/timeout workers)
   - `context.rs` (TX/context resolution)
   - `feedback.rs` (UX/overlay/SFX helpers)
   - `integration_tests.rs` (orchestration invariants)
   - `test_support.rs` (`#[cfg(test)]` fixtures/helpers)

   *Current status:* Behavior-preserving extraction is complete and transitional compatibility wrappers have been removed from `event_loop.rs`; orchestration now calls module implementations directly.

4. **`RadioContext` is resolved twice on press/release.** The event loop reads the WorldModel on press to start the Vosk session, then reads it again on release for dispatch. If radio state changes mid-PTT (frequency swap during transmission), the two contexts may diverge.

   *Assessment: The double-resolution may be intentional.* Press-time context serves grammar selection; release-time context serves dispatch routing. If the pilot switches frequency mid-PTT, the dispatch should route to the *current* frequency (what the recipient hears on), not the stale press-time state. This needs domain analysis before changing — a premature "fix" could mis-route commands.

---

## 3. Testability Assessment

### Test Infrastructure Quality: **Strong, with focused parser/resolver gaps**

The test infrastructure is well-developed for the core pipeline, and former reliability-boundary blind spots (`VoskInProcess` restart logic and `AudioCapture` drain processing) are now covered with targeted tests.

| Component | Test Mechanism | Coverage |
|-----------|---------------|----------|
| `RecognizerBackend` | `MockBackend`, `CapturingBackend`, `ConfigurableBackend`, `SlowBackend`, `FailingHealthBackend` | Full behavioral mock suite |
| `IntentExecutor` | `MockIntentExecutor` | Captures dispatched requests |
| `AudioSource` | `MockAudioSource` (in `event_loop/test_support.rs`) | Full capture mock |
| `UxEventSink` | `CollectingEventSink` | Captures all emitted events |
| `SpeechHandle` | `make_speech_handle*` factories | Parameterized construction |
| `IntentCatalog` | `load_test_catalog*` factories (temp-dir JSON) | Isolated catalogs |
| `SessionFinalizer` | `FinalizerHarness` | Borrowed-context test wrapper |
| `PttDispatcher` | Direct unit tests with real `CoreRuntime` | Behavioral dispatch |
| Orchestrator | Dedicated test module (`orchestrator_tests.rs`) | Comprehensive |
| Event Loop | Module-local tests + `event_loop/integration_tests.rs` | Full press/release + ordering/invariant flow |
| Integration | Dedicated integration suite (`integration_tests.rs`, `#[ignore]` by default) | Real Vosk path |

### Testability Strengths

1. **Trait seams at every boundary.** Every external dependency (audio, recognizer, executor, UX events) has a trait interface with mock implementations. Tests can control exactly what each collaborator returns.

2. **Deterministic async testing.** Tests use `tokio::test(flavor = "current_thread")` to match the actor's runtime flavor, eliminating non-determinism from thread scheduling.

3. **Test helpers are shared.** `test_helpers.rs` provides reusable factories (`make_speech_handle`, mock backends, catalog factories) used across actor, orchestrator, finalizer, and event loop tests.

4. **Test isolation.** Catalog factories create temp directories with minimal JSON definitions, avoiding dependence on the full `intent_definitions/` directory for unit tests. Integration tests separately use the real directory.

### Testability Gaps

1. **`CommandParser` tests are inline but limited.** The parser has tests, but the greedy left-to-right parsing algorithm has corner cases around overlapping recipient/sender tokens, ambiguous cue words, and multi-word callsigns that would benefit from more adversarial test cases.

2. **Property-based testing now present; coverage can still expand.** ✅ **Updated (2026-03-03).** `proptest` suites now exist in `command_parser.rs` (no-panic, normalisation idempotency, empty-config invariants), `universal_resolver.rs` (greedy-stem and resolve no-panic), and `callsign.rs` (normalize idempotency, reflexive equivalence, suffix consumption). Remaining gaps: `normalize_grammar_phrase()` has no property tests, and fuzz testing (e.g., `cargo-fuzz` / `libfuzzer`) is not yet set up.

3. **Cross-language fallback contract now has test coverage.** ✅ **Updated (2026-03-03).** The Rust `AgentAudioSender` sends `{"type":"fallback_audio", ...}` metadata + binary audio frames, and the Agent Service `audio-ws.ts` now handles this message type (see Risk Areas §5). Contract validation via `contracts/fallback-audio.schema.json` + `validate-contracts.js`. Unit tests: 7 in `audio-ws.test.ts` (handler, prompt, log, sentinel) + 8 in `index.test.ts` (filter, guards, two-frame lifecycle, state reset). Remaining gap: no true cross-process integration test — Rust and TS sides are tested independently.

---

## 4. Roles & Responsibilities (RnR)

### Well-Defined Boundaries

| Component | Single Responsibility | Clean? |
|-----------|----------------------|--------|
| `SpeechHandle` | Actor facade — press/release/push_audio/test commands | **Yes** |
| `RecognitionOrchestrator` | Session lifecycle, VAD ingest, partial polling + stage machine, grammar swap, all-silence detection, metrics, fallback routing | **Mixed** — 7 concerns in one dense module |
| `SessionFinalizer` | Recognizer outcome → RecognitionResult mapping | **Yes** |
| `UniversalResolver` | Transcript → (RecipientClass, IntentId) resolution | **Yes** |
| `RecipientResolver` | Spoken token → RecipientClass lookup | **Yes** |
| `CommandParser` | Transcript → StructuredCommand deterministic parse | **Yes** |
| `PttDispatcher` | RecognitionResult → ToolRequest → IntentExecutor | **Yes** |
| `IntentCatalog` | JSON definition loading + phrase→intent resolution | **Yes** |
| `GrammarManager` | Grammar phrase construction + caching | **Yes** |
| `VoskInProcess` | RecognizerBackend impl with OS-thread isolation | **Yes** |
| `PttHandler` | Joystick button → PttEvent state machine | **Yes** |
| `event_loop.rs` | Thin orchestrator over lifecycle modules | **Mostly** |

### RnR Concerns

1. **`event_loop.rs` RnR hotspot is resolved structurally; invariants remain cross-module.** Press/release orchestration has been extracted into dedicated lifecycle modules, with explicit session-transition authority in `session.rs` and worker ownership in `tasks.rs`.

   Residual concern is now maintainability (cross-module ordering invariants), not monolithic handler bloat.

   *Current status:* Completed on 2026-03-02 with preserved behavior/order and no transitional wrappers.

   *Note on `AudioCapture` drain thread:* The drain thread's core processing logic has been extracted into `DrainPipeline` (pure-computation struct with `process_raw()` method), tested by dedicated unit tests. The drain thread closure now focuses on SPSC drain, stop flag, park/unpark, flush-flag sync, and side-effectful dispatch.

2. **`RecognitionOrchestrator` vs `SpeechHandle` actor — overlapping lifecycle concerns.** The actor manages session timeouts, the `session_active` AtomicBool, and partial forwarding. The orchestrator manages session start/audio/release. The boundary is somewhat blurred:
   - Actor decides *when* to start (press command) → calls orchestrator's `on_ptt_start_async`
   - Actor decides *when* to release (release command or timeout) → calls orchestrator's `on_ptt_release_async`
   - Actor forwards 16 kHz and 24 kHz audio → orchestrator pushes to backend

   The orchestrator is stateful (owns `active_session`) but doesn't control its own lifecycle — the actor does. This is an intentional design (actor owns the thread, orchestrator owns the algorithm), but it means reasoning about session state requires reading both files.

   *Recommendation:* Document the actor↔orchestrator contract more explicitly. Consider whether `session_active` should be owned by the orchestrator (returning a bool from `on_ptt_start_async` / `on_ptt_release_async`) rather than being a parallel AtomicBool in the actor.

3. **`RuntimeWiring::new()` remains sequence-sensitive.** The dependency DAG is now documented, but startup initialization still has a strict construction order that can regress if new subsystems are inserted without phase discipline.

   *Current status:* This is now primarily a maintainability/documentation concern (not a missing-architecture concern), and the existing 7-phase DAG comments mitigate most immediate risk.

---

## 5. Risk Areas

| Risk | Severity | Mitigation |
|------|----------|------------|
| **PTT timeout UX/config drift** | **Low** | **Implemented (2026-03-02):** timeout now emits immediate overlay + SFX at timeout boundary via authoritative speech terminal signaling, `ptt_session_end.timedOut` reflects terminal cause truthfully, and session timeout is settings-backed (`speech_session_timeout_secs`, default `20`, min `5`, max `120`). Residual risk is only operator misconfiguration (handled by clamp/default normalization). |
| **Thread scheduling under game load** | **Medium** | Drain thread uses `park_timeout(Duration::from_millis(5))` as fallback wake. DCS World is CPU-intensive; the OS scheduler may not wake the drain thread within 5 ms under high draw-call load, adding latency jitter to the audio pipeline. |
| Double-finalization on timeout race | Low | Session terminal transitions centralized in `session.rs` (`try_mark_timeout`, `mark_released`) with deterministic interleaving/idempotency tests in `event_loop/integration_tests.rs` + module-local tests |
| **Agent fallback audio path fixed** | **Resolved** | **Fixed (2026-03-03).** Agent Service `audio-ws.ts` now handles `fallback_audio` message type, synthesizes a `PttChannelContext` with `is_fallback: true`, and routes to xAI Grok for cloud recognition. Rust `AgentAudioSender` sends two-frame protocol (data + sentinel). `onAudio` filter accepts `is_fallback \|\| SystemAgent`. Contract schema at `contracts/fallback-audio.schema.json`. |
| Agent fallback latency | Low | Fire-and-forget via mpsc. Agent Service WS connect is async/non-blocking (moot if intake path is fixed per above) |
| Grammar explosion with many recipients | Medium | Dynamic grammar generates O(recipients × phrases × templates) entries. Could hit Vosk limits with 10+ recipients |
| `WorldModel` read lock contention during PTT | Low | Short-lived reads, documented lock ordering |

### Cross-Cutting Risk Concerns

1. **4-thread concurrency model under-analyzed.** Main tokio runtime, speech actor thread, drain thread, cpal callback thread — only `PttDispatcher` lock ordering is analyzed. Mixed mutex types (`parking_lot::Mutex` vs `std::sync::Mutex` vs `tokio::Mutex/RwLock`) have different panic semantics across thread boundaries. Verify `parking_lot::Mutex` is never held across `.await` points.

2. **End-to-end failure trace.** When Vosk crashes mid-session: actor returns `Error` → dispatcher maps to `DispatchOutcome::Error` → overlay maps to `[Error] <msg>`. In VR, text-only error feedback may be insufficient — consider explicit error SFX/haptic and durable UX event semantics for failure visibility.

3. **Agent Service fallback boundary is fixed (resolved 2026-03-03).** The Rust `AgentAudioSender` → TypeScript `audio-ws.ts` handoff now works: `fallback_audio` message handling added to `audio-ws.ts`, Rust sender uses two-frame protocol (data `is_final=false` + sentinel `is_final=true`), and `onAudio` accepts `is_fallback || SystemAgent`. Contract validated via `contracts/fallback-audio.schema.json`.

   *LiveKit/xAI Grok integration note:* `docs/design/livekit-voice-agent.md` status corrected to "Stub / Planned". `LiveKitClient.connect()` is a state-toggle stub with no actual transport/session wiring.

4. **Graceful shutdown unanalyzed.** Mid-session teardown safety, Vosk FFI resource freeing, and circuit breaker state leaking across restarts are unaddressed.

---

## 6. Recommendations Summary

### High Priority (Operational Reliability)

1. **Add timeout UX feedback path.** ✅ **Completed (2026-03-02).** Session timeout now emits explicit timeout messaging (overlay + SFX) at timeout boundary via core actor terminal-cause signal consumed by the PTT event loop.

2. **Make session timeout configurable.** ✅ **Completed (2026-03-02).** Replaced hardcoded `Duration::from_secs(20)` in `wiring.rs` with settings-backed `speech_session_timeout_secs` (default `20`, min `5`, max `120`).

3. **Fix rio fallback audio intake.** ✅ **Completed (2026-03-03).** Added `fallback_audio` message handling in `audio-ws.ts`, Rust two-frame protocol in `AgentAudioSender`, `is_fallback` filter in `onAudio`, `fallbackInProgress` session guard, and contract schema at `contracts/fallback-audio.schema.json`.

4. **Improve ambiguous-recipient pilot guidance.** ✅ **Completed (2026-03-04).** `ambiguous_recipient` is now a first-class event kind with `AmbiguousRecipientPayload` (Rust), `AmbiguousRecipientEvent` (TS), and a dedicated HUD panel. Candidates flow end-to-end from `DispatchOutcome::AmbiguousRecipient` through overlay text and the UX event payload.

### Medium Priority

1. **Add grammar size monitoring.** Surface warning telemetry and pilot/developer feedback when dynamic grammar phrase count exceeds a practical threshold.

2. **Deepen Agent Service boundary validation.** ✅ **Completed (2026-03-03).** `contracts/fallback-audio.schema.json` + example fixture added, validated in `validate-contracts.js`. Unit tests cover both Rust sender (15 tests) and TS intake (15 tests) independently. **Cross-process wire contract tests added (2026-03-03):** shared golden binary fixtures in `contracts/fixtures/` are consumed by both Rust (`binary_audio.rs` fixture tests) and TS (`binary-audio.contract.test.ts`) to verify byte-for-byte codec agreement. Manifest-driven validation, encode/decode roundtrips, and `isJsonBuffer()` dispatch safety assertions ensure wire format drift is caught on either side. Remaining: other IPC boundaries (`tool_request`, `tool_response`, `audio_response`) lack similar contract-first validation.

3. **Expand property-based testing coverage.** ✅ **Partially completed (2026-03-03).** Core `proptest` suites now cover `parse_command`, `resolve`, `callsigns_equivalent`, and `consume_spoken_suffix`. Remaining: `normalize_grammar_phrase()` property tests, and `cargo-fuzz` / `libfuzzer` setup.

### Low Priority

1. **Tighten actor↔orchestrator lifecycle contract.** Baseline documentation exists; formalize ownership and invariants for session state vs session timing/timeout transitions (including `session_active`, timeout finalization, and session-end payload semantics).

2. **Update livekit-voice-agent.md status to match implementation.** ✅ **Completed (2026-03-03).** Status changed to "Stub / Planned" in `docs/design/livekit-voice-agent.md`.

3. **Event-loop modularization follow-through.** ✅ **Completed (2026-03-02).** `event_loop.rs` is now a thin orchestrator with lifecycle modules (`press`, `release`, `session`, `tasks`, `context`, `feedback`), integration invariants in `event_loop/integration_tests.rs`, and shared `#[cfg(test)]` scaffolding in `event_loop/test_support.rs`.

4. **Timing-sensitive test hardening (event loop tasks).** ✅ **Completed (2026-03-02).** Backpressure-monitor tests now use explicit `#[cfg(test)]` monitor signals (`Started`, `AlertEmitted`, `AlertSuppressedCooldown`) instead of event-poll loops and fixed sleeps, reducing flake risk while keeping production paths unchanged.

### Deferred / Not Recommended

- **Grammar enum abstraction** — premature without a second grammar consumer. The `RecognizerBackend` trait is the correct extension point.
- **`Vec<Box<dyn RecognizerBackend>>`** — YAGNI. Local Vosk always wins on latency vs. cloud STT; the sequential fallback is correct for this domain.
- **Builder pattern for `RuntimeWiring`** — adds indirection for a linear, run-once construction path. Document, don't abstract.
- **Capture `RadioContext` once on press** — may be incorrect for the domain. Press-time context serves grammar selection; release-time context serves dispatch routing to the *current* frequency.

---

## 7. Overall Assessment

The intent recognition and audio pipeline remains **well-architected at the core**, with strong trait boundaries, actor isolation, and broad behavioral test coverage.

Most previously flagged reliability foundations are now in place (Vosk startup checks, backpressure feedback, restart-path testability, release-to-completion latency instrumentation, timeout UX/config improvements, and the PTT event-loop modularization with explicit terminal-transition authority). Property-based testing has been added for the core parser/resolver/callsign paths (previously flagged as missing).

The cross-language fallback boundary — previously the highest-impact gap — was **fixed on 2026-03-03**: `audio-ws.ts` now handles `fallback_audio`, Rust uses a two-frame protocol, `onAudio` accepts `is_fallback || SystemAgent`, and contract validation is in place. The LiveKit design doc status has been corrected to "Stub / Planned".

Remaining high-value work:

1. ~~Better disambiguation guidance when recipient resolution is ambiguous~~ ✅ **Completed (2026-03-04).** `ambiguous_recipient` is now a first-class event kind with candidates surfaced end-to-end (overlay + HUD panel).
2. ~~Cross-process integration testing at the Rust ↔ Agent Service boundary~~ ✅ **Completed (2026-03-03).** Shared golden binary fixtures in `contracts/fixtures/` now validate byte-for-byte wire format agreement between Rust and TS codecs (see `contracts/fixtures/README.md`).
3. Graceful shutdown analysis (Vosk FFI resource freeing, circuit breaker state across restarts).
4. Grammar size monitoring under high recipient counts.

In short: both the Rust-side architecture and the cross-service fallback boundary are now well-tested, with shared binary fixtures ensuring wire format agreement across the Rust ↔ TS boundary. The remaining gaps are operational hardening (shutdown safety, grammar size monitoring) and contract-first validation for other IPC boundaries.
