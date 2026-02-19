# Design: Vosk Intent Recognizer

> **Status:** Implemented
> **Implementation:** `src/core/speech/`, `src/core/comms/`, `agent-service/`
> **Priority:** HIGH
> **Component:** src/core/speech, src/core/comms, agent-service/

## Problem

Jarvis requires low-latency, privacy-preserving, and reliable speech recognition for primary communication intents. While the Agent Service (xAI Grok) provides powerful natural language understanding, it introduces network latency and cost for every transmission. Local recognition using Vosk allows for:

1. **Near-zero latency** for standard radio calls.
2. **Offline capability** for core flight functions.
3. **Bandwidth optimization** by only falling back to cloud AI for complex or failed recognitions.
4. **Contextual accuracy** through recipient-specific grammar limiting the search space.

## Architecture

The system is built around a "separability boundary" using the `RecognizerBackend` trait, allowing the Core to remain agnostic of the underlying STT engine.

### Components

- **RecognizerBackend (Trait):** Defines the interface for speech-to-intent engines.
- **VoskInProcess (`src/core/speech/worker.rs`):** A local implementation of `RecognizerBackend` using the Vosk library. It runs in a dedicated long-lived `std::thread` to avoid blocking the async executor, communicating via bounded MPSC channels and oneshot replies.
- **RecognitionOrchestrator (`src/core/speech/orchestrator.rs`):** Coordinates the PTT lifecycle, audio capture, grammar selection via `IntentCatalog`, and result dispatch.
- **GrammarManager (`src/core/speech/grammar.rs`):** Generates Vosk-compatible JSON grammars from the `IntentCatalog` for each `RecipientClass`.
- **AudioDualBuffer (`src/core/speech/audio_buffer.rs`):** Captures 24kHz audio from the device and is wired into `SpeechOrchestrator`. It provides a 16kHz stream for Vosk (via `resampler.rs`) and retains a 24kHz ring buffer (up to 10s) for Agent Service fallback.
- **AgentFallbackSender (`src/core/speech/fallback.rs`):** Handles the handoff to the Agent Service when local recognition fails, is uncertain, or errors out. Uses `FallbackContext` (defined in `src/core/speech/mod.rs`) to track session and recipient information.
- **IntentCatalog (`src/core/intents/catalog.rs`):** Authoritative source of intent definitions and phrases, used to map transcribed text back to canonical `IntentId`s.

### Implementation Details

```rust
pub enum RecipientClass {
    ATC,
    Carrier,
    AWACS,
    Tanker,
    Flight,
    Crew,
    JTAC,
}

pub enum RecognitionOutcome {
    Intent { id: String, confidence: f32, raw_text: String },
    Unknown { raw_text: String },
    Timeout,
    Overloaded,
    Error(String),
}

pub trait RecognizerBackend: Send + 'static {
    fn start_session(&self, config: SessionConfig) -> Result<SessionHandle, String>;
    fn push_audio(&self, session: &SessionHandle, chunk: &AudioChunk) -> Result<(), String>;
    fn end_session(&self, session: SessionHandle) -> Result<RecognitionOutcome, String>;
}
```

## Data Flow

```
PTT Press → resolve_channel_context() → RecipientClass
    ↓
AudioDualBuffer.push_chunk_24k() 
    ├─ resample_24k_to_16k() ──→ Vosk Worker → RecognitionOutcome
    └─ 24k Ring Buffer ──────────────────────→ (on fallback) AgentFallbackSender
```

1. **PTT Press:** The pilot activates a radio or ICS. The `main.rs` PTT loop identifies the `RecipientClass` based on the PTT channel.
2. **Grammar Loading:** `GrammarManager` provides the pre-generated JSON grammar for that class.
3. **Audio Capture:** `AudioDualBuffer` receives 24kHz samples.
   - It stores up to 10 seconds of raw 24kHz audio in a `VecDeque` ring buffer.
   - It resamples the chunk to 16kHz and streams it to the `VoskInProcess` worker.
4. **Recognition:** The worker processes audio against the constrained grammar.
5. **Outcome:**
   - **Intent:** `RecognitionOrchestrator` uses `IntentCatalog.resolve_phrase()` to find the canonical `IntentId`. If found, it returns `RecognitionResult::Dispatched(id)`.
   - **Unknown/Timeout/Overloaded/Error:** The 24kHz audio buffer is drained and sent to the Agent Service via `AgentFallbackSender.send_audio_for_recognition()`.

## Key Decisions

1. **Dedicated Worker Thread:** Vosk is CPU-intensive and synchronous. We use a long-lived `std::thread` with bounded channels instead of `tokio::spawn_blocking` to ensure predictable performance and avoid executor starvation.
2. **Bounded Channels:** Interaction with the worker thread uses bounded channels (size 32). If the worker is overloaded, the system immediately falls back to the Agent Service.
3. **Linear Resampling:** Simple 3:2 linear interpolation is used for 24kHz to 16kHz conversion, providing a good balance between performance and quality for speech recognition.
4. **Stateless Resampling:** The resampler is stateless, processing chunks independently.
5. **Session-Locked Grammar:** The grammar is fixed at the start of the PTT start. Rapid re-presses or state changes during a transmission do not affect the current recognition session.
6. **Feature Flagging:** Vosk dependency is optional via the `vosk-recognition` Cargo feature, allowing the core to build on platforms where libvosk is unavailable.

## Known Limitations

- **Model Size:** Initial implementation uses the "small" Vosk model (`vosk-model-small-en-us-0.15`) to conserve memory and disk space; accuracy is lower than large models but sufficient for constrained grammars.
- **Hot-Reload:** Grammar changes require a core restart or a specific "reload" command; they are not live-patched during a transmission.
- **Session Isolation:** Only one recognition session can be active at a time per Core instance.
- **No AIRIO/Jester Support:** Jester commands use a different menu-based approach and are not yet integrated into the constrained grammar system.
- **Windows Path:** `libvosk.dll` must be present in the system PATH or application directory on Windows.
- **Grammar Constraints:** Phrases not explicitly in the `intent_definitions` JSON files will be treated as `[unk]` and fall back to the Agent Service.

## Future Work

- **Two-stage Grammar Swap:** Support for parameterized commands (e.g., AIRIO "tune radio to [frequency]") by swapping grammars mid-session.
- **Map-Aware Filtering:** Restrict ATC grammar to the currently active/nearest airfield based on DCS telemetry.
- **Model Selection UI:** Allow users to choose between "small" and "large" models in the launcher settings.
- **Partial Result Streaming:** Stream partial transcription results to the overlay for real-time feedback.
- **Dynamic Phrases:** Inject dynamic callsigns or frequencies from the `WorldModel` into the grammar at runtime.
