# Startup Vosk Health Check + Error UX Path — Design Plan (v3.1)

**Date:** 2026-03-01
**Status:** Archived design record. The speech health gate is implemented and
documented in [../../crates/kiki-speech/architecture.md](../../crates/kiki-speech/architecture.md).
**Scope:** `crates/kiki-core/src/speech/`, `crates/kiki-desktop/src/wiring.rs`, `crates/kiki-desktop/src/ptt/event_loop.rs`, `crates/kiki-desktop/src/ux_events.rs`, `crates/kiki-desktop/src/commands/status.rs`, `desktop/src/`
**Prerequisite:** [Speech Module Architecture](../../crates/kiki-speech/architecture.md)

---

## Problem Statement

The Vosk speech recognition backend currently fails silently. When the Vosk
DLL is missing from PATH or the model directory is invalid,
`VoskInProcess::new()` succeeds (it only spawns a thread and stores a channel
sender). Model loading happens asynchronously on the worker thread as the first
line of `worker_loop()`. If `vosk::Model::new()` returns `None`, the worker
stays alive but rejects every `StartSession` with
`Err("failed to load Vosk model")`.

The circuit breaker (3 restart attempts) only detects **thread death** (dead
channel), not model-load failure. When a PTT press triggers
`PttPressOutcome::Error(e)`, it is **only logged** — no overlay, no SFX, no
UI indicator. A pilot in VR discovers broken speech recognition only when they
press PTT and get silence.

### Current Failure Flow

```
VoskInProcess::new(model_path)
  └─ spawn_worker() → thread starts
       └─ worker_loop():
            └─ vosk::Model::new(&model_path) → None  (DLL missing / bad path)
            └─ loop: every StartSession → Err("failed to load Vosk model")
                                         ↑ only logged, never surfaced to UI
```

---

## Design

### Guiding Principles

1. **Non-fatal startup** — Vosk failure degrades only voice commands; DCS-BIOS,
   VAICOM, overlays, and radio panel continue to function.
2. **No new mutexes** — derive breaker status from existing `RestartState` +
   channel liveness inside `health_check()`. Eliminates lock-ordering risk.
3. **Two-phase startup** — probe in `RuntimeWiring::new()` (Tauri-independent),
   emit in `wire_tauri()` (AppHandle-dependent).
4. **Complementary checks** — pre-flight filesystem validation provides fast
   actionable diagnostics; FFI health check confirms the model actually loaded.
   Errors are composed, not shown independently.
5. **Rate-limited pilot feedback** — overlay + SFX suppressed within 30 s
   window; UX events always flow to the frontend.

### Architecture Fit

```
┌─────────────────────────────────────────────────────────────────────────┐
│  RuntimeWiring::new()  (Tauri-independent)                              │
│    5a. validate_vosk_prerequisites(model_path)  → diagnostic string     │
│    5b. rt.block_on(timeout(5s, speech_handle.health_check()))           │
│         └─ ControlCommand::HealthCheck                                  │
│              └─ orchestrator.check_backend_health()                     │
│                   └─ backend.health_check()                             │
│                        └─ WorkerCommand::HealthCheck                    │
│                             └─ worker_loop: model.is_some()?            │
│    → stores startup_speech_error: Option<String>                        │
├─────────────────────────────────────────────────────────────────────────┤
│  wire_tauri()  (AppHandle available)                                    │
│    6. Reads startup_speech_error                                        │
│       → overlay "[Speech Offline] {error}" (10 s)                       │
│       → SfxId::Error                                                    │
│       → log error!                                                      │
├─────────────────────────────────────────────────────────────────────────┤
│  PTT Event Loop  (runtime)                                              │
│    7. PttPressOutcome::Error(e) →                                       │
│       → overlay + SfxId::Error  (rate-limited 30 s)                     │
│       → always: log warn                                                │
└─────────────────────────────────────────────────────────────────────────┘
```

---

## Phase 1 — Core + Pilot Feedback

### Step 1: `BackendHealthStatus` enum + `health_check()` on trait

**File:** `crates/kiki-core/src/speech/mod.rs`

Add a two-variant enum and a default-implemented trait method:

```rust
/// Health status reported by a recognition backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackendHealthStatus {
    /// Backend is ready to accept sessions.
    Healthy,
    /// Backend cannot accept sessions.
    Unavailable { reason: String },
}

// Inside RecognizerBackend trait:
/// Probe backend readiness; default returns `Healthy`.
async fn health_check(&self) -> BackendHealthStatus {
    BackendHealthStatus::Healthy
}
```

**Rationale:** A simpler two-variant enum matches reality — Vosk either loads or
it doesn't; there is no "degraded but working" state. A `Degraded` variant can
be added when a concrete use case exists. The default `Healthy` return means
existing mock backends (`MockBackend`, `CapturingBackend`, etc.) inherit it with
no changes.

---

### Step 2: Pre-flight filesystem validator

**File:** `crates/kiki-core/src/speech/worker.rs` (or new `crates/kiki-core/src/speech/vosk_preflight.rs`)

```rust
/// Sentinel files whose presence signals a usable Vosk model directory.
/// Used for advisory diagnostics only — directory existence is the hard gate.
const EXPECTED_MODEL_FILES: &[&str] = &[
    "am/final.mdl",
    "conf/mfcc.conf",
];

/// Validate that the Vosk model directory exists and contains expected files.
///
/// * **Hard gate:** model directory must exist — returns `Err` immediately if not.
/// * **Advisory:** missing sentinel files append warnings to the error but do not
///   fail the check (model format variants may omit some files).
///
/// Returns `Ok(())` if the hard gate passes, or `Err(reason)` with an actionable
/// message on the first failure detected.
pub fn validate_vosk_prerequisites(model_path: &str) -> Result<(), String> { ... }
```

**Rationale:** `vosk::Model::new()` returns `Option<Model>` — no error details
from the FFI. Pre-flight validation catches the most common failure (model not
downloaded or wrong path) in ~1 ms with an actionable message like
`"Vosk model directory not found: {path}"`, instead of making the user wait for
a 5 s timeout and seeing a generic "failed to load Vosk model."

Directory existence is the hard gate because all Vosk model variants share that
requirement. Individual file checks are advisory because small/large/community
model variants may differ in internal structure (e.g., `graph/Gr.fst` vs
`graph/HCLr.fst`). The sentinel list is a module constant for maintainability.

---

### Step 3: Implement `health_check()` on `VoskInProcess`

**File:** `crates/kiki-core/src/speech/worker.rs`

Add `WorkerCommand::HealthCheck { reply: oneshot::Sender<BackendHealthStatus> }`
to the command enum. Handle in both `#[cfg]` branches:

- **`vosk-recognition` enabled:** worker loop checks `model.is_some()` →
  replies `Healthy` or `Unavailable { reason: "Vosk model failed to load" }`.
- **Stub (feature disabled):** replies
  `Unavailable { reason: "vosk-recognition feature not compiled" }`.

The `VoskInProcess::health_check()` impl:

1. Sends `WorkerCommand::HealthCheck` via the channel.
2. If send fails (channel dead / worker thread died):
   - Calls existing `try_restart()`.
   - If restart succeeds → retry on the new channel.
   - If restart fails (circuit breaker open) → return
     `Unavailable { reason }` using the `try_restart()` error string.
3. Awaits the oneshot reply.
4. If the oneshot is dropped without a reply (worker died between receiving
   the command and replying) → return
   `Unavailable { reason: "worker died while processing health check" }`.

**No new mutex is added.** Breaker status is derived from the existing
`RestartState` + channel liveness. Lock ordering remains: `restart_state →
inner` (unchanged from current code).

> **Implementation note — model path access:** The model path is currently
> resolved inside `create_default_backend()` and not returned. Extract a public
> helper `resolve_model_path(workspace: &Path) -> String` in
> `crates/kiki-core/src/speech/mod.rs` (called by both `create_default_backend()` and
> step 5a) to avoid duplicating the path resolution logic.

---

### Step 4: Expose via `RecognitionOrchestrator` + `SpeechHandle`

**Files:** `crates/kiki-core/src/speech/orchestrator.rs`, `crates/kiki-core/src/speech/actor.rs`

- Add `RecognitionOrchestrator::check_backend_health() -> BackendHealthStatus`
  delegating to `self.backend.health_check()`.

- Add `ControlCommand::HealthCheck { reply: oneshot::Sender<BackendHealthStatus> }`
  to the actor command enum. The actor's `run_actor()` match arm calls
  `orchestrator.check_backend_health()` and sends the result through the
  oneshot.

- Public API: `SpeechHandle::health_check() -> Result<BackendHealthStatus, String>`
  where `Err` means the actor itself is offline (control channel closed).

This maintains the invariant that all Vosk interaction flows through the actor's
single-threaded tokio runtime.

---

### Step 5: Probe health during startup

**File:** `crates/kiki-desktop/src/wiring.rs` (inside `RuntimeWiring::new()`)

Two sub-steps, executed after `speech_handle` is constructed:

**5a. Pre-flight filesystem check:**

```rust
let preflight_error = validate_vosk_prerequisites(&model_path).err();
if let Some(ref e) = preflight_error {
    log::error!("[startup] Vosk pre-flight failed: {e}");
}
```

Continue construction regardless — the backend will fail gracefully per step 3.

**5b. FFI health probe:**

```rust
// Safety: block_on() is safe here because RuntimeWiring::new() runs
// before the Tauri event loop starts (called inside Builder::setup()).
let health = rt.block_on(async {
    tokio::time::timeout(
        Duration::from_secs(5),
        speech_handle.health_check(),
    ).await
});
```

Compose the result:

| health_check result | preflight_error | Stored `startup_speech_error` |
|---------------------|-----------------|-------------------------------|
| `Healthy` | `None` | `None` (all good) |
| `Healthy` | `Some(e)` | `None` (FFI succeeded despite filesystem concern) |
| `Unavailable { reason }` | `Some(detail)` | `Some("Vosk model failed to load ({detail}). Restart the app to retry.")` |
| `Unavailable { reason }` | `None` | `Some("{reason}. Restart the app to retry.")` |
| Timeout | `Some(detail)` | `Some("Speech engine startup timed out (>5 s). Pre-flight: {detail}.")` |
| Timeout | `None` | `Some("Speech engine startup timed out (>5 s). It may still be loading.")` |
| Actor offline | any | `Some("Speech actor failed to start.")` |

Store result in `startup_speech_error: Option<String>` field on
`RuntimeWiring`. **Do not fail startup.**

---

### Step 6: Emit startup error feedback in `wire_tauri()`

**File:** `crates/kiki-desktop/src/wiring.rs` (inside `wire_tauri()`)

After `AppHandle` is available, read `self.startup_speech_error`.
**Must be inserted after VR overlay wiring** (after the `overlay_tx`
broadcast subscriber is registered) so VR pilots see the message.

```rust
if let Some(ref error) = self.startup_speech_error {
    log::error!("[startup] Speech engine unhealthy: {error}");

    let msg = format!("[Speech Offline] {error}");

    // Desktop overlay (Tauri frontend)
    event_sink.emit_overlay(&msg, Some(10_000));

    // VR overlay (broadcast channel → VrOverlayHandle)
    let _ = overlay_tx.send(OverlayPayload::Subtitle {
        version: CONTRACT_VERSION.to_string(),
        text: msg.clone(),
        severity: Some(OverlaySeverity::Error),
        trace_id: None,
    });

    // Audible error tone
    if let Some(sfx) = sfx_bank.lock().get(SfxId::Error) {
        audio_mixer.lock().play_oneshot(AudioLane::Sfx, sfx);
    }
}
```

This respects the `new()` / `wire_tauri()` layering boundary — probe where
Tauri-independent, emit where `UxEventSink` is available. Both VR and
desktop pilots receive the startup error overlay.

---

### Step 7: Surface error on PTT press with rate limiting

**File:** `crates/kiki-desktop/src/ptt/event_loop.rs`

In the `PttPressOutcome::Error(e)` match arm (currently log-only):

```rust
PttPressOutcome::Error(e) => {
    log::warn!("[{}] Vosk start failed: {e}", utc_timestamp_ms());

    // Rate-limit overlay + SFX to avoid VR spam
    let now = Instant::now();
    let should_feedback = last_error_feedback_at
        .map_or(true, |t| now.duration_since(t) > Duration::from_secs(30));

    if should_feedback {
        last_error_feedback_at = Some(now);

        let msg = format!("[Speech Error] {e}");

        // VR overlay (broadcast channel)
        let _ = ctx.overlay_tx.send(OverlayPayload::Subtitle {
            version: CONTRACT_VERSION.to_string(),
            text: msg.clone(),
            severity: Some(OverlaySeverity::Error),
            trace_id: None,
        });

        // Desktop overlay (Tauri frontend)
        ctx.event_sink.emit_overlay(&msg, Some(5_000));

        // Audible error tone
        if let Some(sfx) = ctx.sfx_bank.lock().get(SfxId::Error) {
            ctx.audio_mixer.lock().play_oneshot(AudioLane::Sfx, sfx);
        }
    }
}
```

Declare `let mut last_error_feedback_at: Option<Instant> = None;` in
`run_ptt_event_loop()` and pass as `&mut Option<Instant>` to
`handle_ptt_pressed()`. `Instant` is monotonic on all platforms. The event loop
is a single `tokio::spawn`'d sequential task — no concurrent access.

---

### Step 8: Mock backends + unit tests

**File:** `crates/kiki-core/src/speech/test_helpers.rs`

- Existing mocks (`MockBackend`, `CapturingBackend`, `ConfigurableBackend`,
  `SlowBackend`) inherit the default `Healthy` from the trait — no changes
  needed.
- Add `FailingHealthBackend` returning `Unavailable { reason }`.

**Tests** (across existing test files):

| Test | Asserts |
|------|---------|
| Pre-flight validator: dir missing | `Err` with actionable path |
| Pre-flight validator: dir present | `Ok(())` |
| `VoskInProcess::health_check()` via stub | `Unavailable` |
| `health_check()` with dead channel + breaker open | `Unavailable` from `try_restart()` error |
| `SpeechHandle::health_check()` propagation | Result passes through actor command path |
| PTT press error → overlay + SFX (via `CollectingEventSink`) | UX events emitted |
| Rate limiter: 2nd error within 30 s | Overlay suppressed |
| Startup with unhealthy backend | `startup_speech_error` is `Some`, no panic |

---

## Phase 2 — Frontend Health Integration (follow-up PR)

### Step 9: `speech_engine_error` UX event + contract schema

**Files:** `crates/kiki-desktop/src/ux_events.rs`, `contracts/ui-event-speech-engine-error.schema.json`

```rust
#[derive(Serialize, Clone, Debug)]
pub(crate) struct SpeechEngineErrorPayload {
    pub kind: &'static str,          // "speech_engine_error"
    #[serde(rename = "observedAt")]
    pub observed_at: String,
    pub error: String,
    pub recoverable: bool,
}
```

Emit from step 6 (startup) and step 7 (PTT error). Run
`npm run validate:contracts` to ensure schema alignment.

---

### Step 10: `get_speech_health` Tauri command (live probe)

**File:** `crates/kiki-desktop/src/commands/status.rs`

```rust
#[tauri::command]
pub async fn get_speech_health(state: State<'_, AppState>) -> Result<Value, String> {
    let result = tokio::time::timeout(
        Duration::from_secs(2),
        state.speech_handle.health_check(),
    ).await;

    match result {
        Ok(Ok(BackendHealthStatus::Healthy)) => Ok(json!({
            "healthy": true, "error": null
        })),
        Ok(Ok(BackendHealthStatus::Unavailable { reason })) => Ok(json!({
            "healthy": false, "error": reason
        })),
        Ok(Err(e)) => Ok(json!({
            "healthy": false, "error": format!("Speech actor offline: {e}")
        })),
        Err(_) => Ok(json!({
            "healthy": false, "error": "Health check timed out"
        })),
    }
}
```

**Live probe** — always calls through the actor chain with 2 s timeout. No
cached state to go stale. Adds ~1 ms latency per poll; acceptable for a
5 s polling interval. Also update `get_core_health()` to include
`speech_status` in its response.

---

### Step 11: "Speech Recognition" row in SystemHealthView

**Files:** `desktop/src/components/views/SystemHealthView.tsx`,
`desktop/src/core/coreApi.ts`

Add `getSpeechHealth()` SDK wrapper calling `invoke("get_speech_health")`.
Add to the existing 5 s `Promise.all` polling loop in `SystemHealthView`.
Display green check when healthy, red indicator with error message when
unhealthy.

---

### Step 12: Frontend `speech_engine_error` handler

**Files:** `desktop/src/hooks/useUxEvents.ts`,
`desktop/src/types/ux-events.ts`

Add `speech_engine_error` to the discriminated union type. Handle in the
existing `useUxEvents` hook (follows established `"ux-event"` channel
pattern). Deduplicate repeated identical events — show "repeated N times"
counter rather than N identical entries.

---

### Step 13: `ActionFeedbackView` deduplication

**File:** `desktop/src/components/views/ActionFeedbackView.tsx`

Ensure `speech_engine_error` events display with deduplication so rapid PTT
presses don't flood the event log.

---

## Verification

- `cargo test --workspace` — all existing + new tests pass
- `cargo clippy --workspace` — no new warnings
- Phase 2: `npm run validate:contracts` — new schema passes
- Manual: rename Vosk model dir → launch → confirm error overlay within ~5 s,
  PTT press produces error SFX + overlay (once per 30 s)
- VR: confirm overlay visible and error SFX audible; no spam on repeated
  PTT press

---

## Decisions Log

| Decision | Rationale |
|----------|-----------|
| `Healthy \| Unavailable` over 3-variant enum | `Degraded` has no current consumer; trivial to add later |
| No new mutex on `VoskInProcess` | Derive breaker status from existing `RestartState` + channel liveness |
| Live probe for `get_speech_health` (Phase 2) | Always calls through actor chain (2 s timeout); no cached status to go stale |
| Two-phase delivery | Phase 1 (8 steps, Rust-only) solves pilot-facing problem; Phase 2 (5 steps, TS frontend) adds dashboard polish |
| 5 s startup timeout (not 10 s) | Model loads are fast on success; slow timeout = something is wrong |
| Timeout ≠ permanent failure | Message says "may still be loading"; confirmed failures say "Restart the app to retry" |
| Pre-flight + FFI health complementary | Pre-flight: fast + actionable diagnostics; FFI: confirms model actually loaded |
| Non-fatal startup | Speech failure degrades voice only; DCS-BIOS, VAICOM, overlays, radio panel continue |
| Rate-limited PTT feedback (30 s) | Prevents VR overlay spam; UX events always flow for frontend state tracking |
| Two-phase startup (`new()` / `wire_tauri()`) | Probe where Tauri-independent; emit where `UxEventSink` available |

---

## Review History

- **v1:** Initial plan. Two blockers found: (1) UxEventSink unavailable in
  `RuntimeWiring::new()`, (2) stale AtomicBool after circuit breaker opens.
  Multiple medium issues: under-specified return type, overlay spam, no
  pre-flight validation, stub cfg unhandled, missing contract schema.
- **v2:** Fixed all v1 issues. One area found unsound: two independent data
  stores (`VoskInProcess.breaker_error` and `RuntimeWiring.SpeechHealthStatus`)
  with no sync mechanism. Over-scoped.
- **v3:** Eliminated separate `breaker_error` mutex — derive from existing
  `RestartState`. Simplified enum to `Healthy | Unavailable`. Live probe for
  `get_speech_health` (no cached status). Split into Phase 1 / Phase 2.
  Pre-flight errors composed with health check errors.
- **v3.1 (this):** Architect approved-with-minor-notes; critic
  approved-with-notes. Incorporated final feedback:
  - Step 6: dual-channel overlay (desktop + VR via `overlay_tx`),
    insertion point specified after VR wiring.
  - Step 7: dual-channel overlay (VR + desktop), rate limiter state
    passed as `&mut Option<Instant>` to `handle_ptt_pressed()`.
  - Step 3: specified oneshot-reply-drop behavior → `Unavailable`.
  - Step 3: added implementation note to extract `resolve_model_path()`
    public helper to avoid path-resolution duplication.
  - Step 5: error composition table expanded — timeout + pre-flight
    composes the diagnostic instead of discarding it.
  - Step 2: directory existence is the hard gate; individual file checks
    are advisory (model format variants may differ).
