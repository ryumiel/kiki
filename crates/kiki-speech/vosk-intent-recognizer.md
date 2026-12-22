# Vosk Intent Recognizer

> **Status:** Implemented (including two-stage grammar swap)
> **Implementation:** [Local Vosk worker](src/worker.rs), [fallback wiring](../kiki-runtime/src/wiring.rs), and [audio sender](../kiki-runtime/src/rio_audio_sender.rs)
> **Priority:** HIGH
> **Components:** `kiki-speech` owns recognition; `kiki-runtime` sends fallback audio. The former `rio/` package is historical.

This supporting subsystem note captures the recognizer boundary, worker model,
and grammar mechanics behind Kiki's speech stack. The canonical cross-module
architecture remains in [../../docs/arch/overview.md](../../docs/arch/overview.md).

## Problem

Kiki requires low-latency, privacy-preserving, and reliable speech recognition for primary communication intents. While Rio (xAI Grok) provides powerful natural language understanding, it introduces network latency and cost for every transmission. Local recognition using Vosk allows for:

1. **Near-zero latency** for standard radio calls.
2. **Offline capability** for core flight functions.
3. **Bandwidth optimization** by only falling back to cloud AI for complex or failed recognitions.
4. **Contextual accuracy** through recipient-specific grammar limiting the search space.

## Architecture

The system is built around a "separability boundary" using the
`RecognizerBackend` trait plus an async `SpeechHandle` actor, allowing the Core
to remain agnostic of the underlying STT engine while keeping callback-rate
ingestion non-blocking. Control-plane failures now use typed `SpeechError`
values rather than `Result<_, String>`.

### Components

- **RecognizerBackend (Trait):** Defines the interface for speech-to-intent engines. Control-plane methods are async (`start_session`, `swap_grammar`, `partial_result`, `end_session`) while high-rate audio ingestion remains non-blocking (`push_audio` via bounded `try_send`).
- **VoskInProcess (`crates/kiki-speech/src/worker.rs`):** Local `RecognizerBackend` implementation using Vosk. It runs on a dedicated worker thread and processes commands through async channel operations (`send().await` / oneshot `.await`) instead of Tokio blocking channel APIs.
- **SpeechHandle (`crates/kiki-speech/src/actor.rs`):** Async actor API for desktop/PTT integration. Exposes `press`, bounded enqueue `push_audio_chunk_24k`, and `release`.
- **RecognitionOrchestrator (`crates/kiki-speech/src/orchestrator.rs`):** Coordinates PTT lifecycle, grammar selection via `IntentCatalog`, and fallback behavior while being driven from actor-owned async context.
- **GrammarManager (`crates/kiki-speech/src/grammar.rs`):** Generates Vosk-compatible JSON grammars from the `IntentCatalog` for each `RecipientClass`.
- **AgentAudioBuffer (`crates/kiki-speech/src/audio_buffer.rs`):** Retains 24 kHz fallback audio while 16 kHz recognition audio arrives on the separate direct path.
- **RioAudioSender (`crates/kiki-runtime/src/rio_audio_sender.rs`):** Handles the handoff to rio when local recognition fails or is unavailable. Uses `FallbackContext` from `crates/kiki-speech/src/lib.rs` to track session and recipient information.
- **IntentCatalog (`crates/kiki-core/src/intents/catalog.rs`):** Authoritative source of intent definitions and phrases, used to map transcribed text back to canonical `IntentId`s.

### Implementation Details

`RecipientClass` is defined in `crates/kiki-core/src/routing.rs` and is not restated here.

```rust
pub enum RecognitionOutcome {
    Intent { id: String, confidence: f32, raw_text: String },
    Unknown { raw_text: String },
    Timeout,
    Overloaded,
    Error(String),
}

pub trait RecognizerBackend: Send + Sync + 'static {
    async fn start_session(&self, config: SessionConfig) -> Result<SessionHandle, SpeechError>;
    fn push_audio(&self, session: &SessionHandle, chunk: &AudioChunk) -> Result<(), SpeechError>;
    /// Swap the active grammar mid-session for two-stage parameterized recognition.
    async fn swap_grammar(
        &self,
        session: &SessionHandle,
        grammar_json: &str,
    ) -> Result<(), SpeechError>;
    /// Get the current partial transcript without ending the session.
    async fn partial_result(&self, session: &SessionHandle) -> Result<String, SpeechError>;
    async fn end_session(
        &self,
        session: SessionHandle,
    ) -> Result<RecognitionOutcome, SpeechError>;
}
```

## Data Flow

```
PTT Press → SpeechHandle.press() → RecipientClass session
    ↓
Audio callback / drain thread → SpeechHandle.push_audio_chunk_24k() (bounded try_send)
  ↓
AgentAudioBuffer.push_chunk_24k_only()
    └─ 24k Ring Buffer ──────────────────────→ (on fallback) RioAudioSender
```

1. **PTT Press:** The pilot activates a radio or ICS. The `main.rs` PTT loop identifies the `RecipientClass` based on the PTT channel.
2. **Grammar Loading:** `GrammarManager` provides the pre-generated JSON grammar for that class.
3. **Audio Capture:** the runtime drain thread fans device audio into a 24 kHz fallback path and a direct 16 kHz recognition path.
    - `AgentAudioBuffer` stores up to 10 seconds of raw 24kHz audio in a ring buffer.
    - The direct 16 kHz path streams voiced chunks to the `VoskInProcess` worker.
4. **Recognition:** The worker processes audio against the constrained grammar.
5. **Outcome:**
    - **Intent:** `RecognitionOrchestrator` resolves the canonical intent through the catalog/finalizer path and returns a structured `RecognitionResult`.
    - **Unknown/Timeout/Overloaded/Error:** The 24kHz audio buffer is drained and sent to Rio via `RioAudioSender::send_audio_for_recognition()`.

## Two-Stage Grammar Swap

Parameterized commands (e.g., crew "request refueling" followed by a fuel type) are handled by
swapping the Vosk grammar mid-session after the trigger phrase is detected.

### Orchestrator State Machine

The `RecognitionOrchestrator` tracks a `RecognitionStage` per active session:

```
PTT Press
    │
    ▼
[Command]  ──── partial matches trigger phrase? ──→  [AwaitingSwap]
                                                            │
                                            500 ms stabilisation window elapsed?
                                                            │
                                                            ▼
                                                    [Parameter]  ──→ end_session → DispatchedWithParameter
```

- **Command:** Normal single-stage recognition. Partial results are polled every 4 resampled
  16 kHz chunks. If a partial transcript matches a phrase belonging to a parameterized intent,
  the stage advances to `AwaitingSwap`.
- **AwaitingSwap:** A 500 ms stabilisation window prevents premature grammar swaps caused by
  fleeting partial-result matches. Once the same intent is still matched after 500 ms, the
  orchestrator calls `backend.swap_grammar()` and advances to `Parameter`.
- **Parameter:** Audio continues to flow into the new (parameter-capture) grammar. On PTT
  release, `end_session()` returns the captured parameter text, and the orchestrator emits
  `RecognitionResult::DispatchedWithParameter { intent_id, parameter }`.

If PTT is released while in `AwaitingSwap`, or if `swap_grammar` fails, the flow degrades
gracefully to the normal single-stage outcome.

### Intent Definition Schema

Intents that accept a parameter declare a `parameter_grammar` array in their JSON definition:

```json
{
  "id": "COMMS.CREW_REQUEST_REFUELING",
  "description": "Request refueling from ground crew",
  "phrases": ["request refueling"],
  "parameter_grammar": ["jet fuel", "diesel", "avgas", "[unk]"]
}
```

`GrammarManager` pre-serialises these arrays to Vosk-format JSON strings keyed by intent ID,
allowing O(1) lookup during the swap.

### Data Flow (Two-Stage)

```
PTT Press → RecipientClass → stage-1 grammar
    │
    ├─ direct 16kHz path → VoskInProcess (stage-1 grammar)
    │       │
    │       └─ every 4 chunks: backend.partial_result()
    │               │
    │               └─ matches parameterized intent phrase?
    │                       │ yes (500 ms stable)
    │                       ▼
    │               backend.swap_grammar(parameter_grammar_json)
    │
    ├─ direct 16kHz path → VoskInProcess (stage-2 grammar)
    │
PTT Release → backend.end_session() → Intent { raw_text = parameter }
    │
    └─ RecognitionResult::DispatchedWithParameter { intent_id, parameter }
```

## Key Decisions

1. **Dedicated Worker Thread:** Vosk is CPU-intensive and synchronous. We use a long-lived `std::thread` with bounded channels instead of `tokio::spawn_blocking` to ensure predictable performance and avoid executor starvation.
2. **Bounded Channels:** Interaction with the worker thread uses bounded channels (size 32). If the worker is overloaded, the system immediately falls back to Rio.
3. **Dual-path ingest:** production recognition uses a direct 16kHz path from the runtime drain thread while retaining a 24kHz fallback buffer for cloud handoff.
4. **Retained resampler utility:** the 24kHz→16kHz polyphase resampler remains available for standalone processing and validation, but it is no longer the hot-path production ingest step.
5. **Session-Locked Grammar:** The grammar is fixed at the start of the PTT start. Rapid re-presses or state changes during a transmission do not affect the current recognition session.
6. **Feature Flagging:** Vosk dependency is optional via the `vosk-recognition` Cargo feature, allowing the core to build on platforms where libvosk is unavailable.

## Known Limitations

- **Model Size:** Initial implementation uses the "small" Vosk model (`vosk-model-small-en-us-0.15`) to conserve memory and disk space; accuracy is lower than large models but sufficient for constrained grammars.
- **Hot-Reload:** Grammar changes require a core restart or a specific "reload" command; they are not live-patched during a transmission.
- **Session Isolation:** Only one recognition session can be active at a time per Core instance.
- **No AIRIO/Jester Support:** Jester commands use a different menu-based approach and are not yet integrated into the constrained grammar system.
- **Windows Path:** `libvosk.dll` must be present in the system PATH or application directory on Windows.
- **Grammar Constraints:** Phrases not explicitly in the `contracts/intents` JSON files will be treated as `[unk]` and fall back to Rio.

## Future Work

- **Map-Aware Filtering:** Restrict ATC grammar to the currently active/nearest airfield based on DCS telemetry.
- **Model Selection UI:** Allow users to choose between "small" and "large" models in the launcher settings.
- **Partial Result Streaming:** Stream partial transcription results to the overlay for real-time feedback.
- **Dynamic Phrases:** Inject dynamic callsigns or frequencies from the `WorldModel` into the grammar at runtime.
