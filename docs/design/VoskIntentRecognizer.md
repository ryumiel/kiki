# Design: Vosk Intent Recognizer

> **Status:** Draft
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
- **VoskInProcess:** A local implementation of `RecognizerBackend` using the Vosk library. It runs in a dedicated long-lived `std::thread` to avoid blocking the async executor.
- **RecognitionOrchestrator:** Coordinates the PTT press, audio capture, grammar selection, and result dispatch.
- **AudioDualBuffer:** Captures 24kHz audio from the device. It provides a 16kHz stream for Vosk and retains the 24kHz buffer for Agent Service fallback.
- **AgentFallbackSender:** Handles the handoff to the Agent Service when local recognition fails or is bypassed.

## Data Flow

```
PTT Press → resolve RecipientClass
    ↓
AudioDualBuffer ──16k──→ VoskWorker → RecognitionOutcome
    └──24k buffer────────────────────→ (on fallback) AgentFallbackSender
```

1. **PTT Press:** The pilot activates a radio or ICS. The Core identifies the `RecipientClass` (ATC, Carrier, AWACS, etc.) based on frequency or PTT context.
2. **Grammar Loading:** `GrammarManager` selects the corresponding grammar pack.
3. **Audio Capture:** `AudioDualBuffer` begins recording. 16kHz audio is streamed to the `VoskWorker`.
4. **Recognition:** The worker processes audio against the constrained grammar.
5. **Outcome:**
   - **Match:** The recognized intent is dispatched to `ToolBridge` for execution.
   - **Unknown/Timeout/Overloaded:** The 24kHz audio buffer is drained and sent to the Agent Service via `AgentFallbackSender`.

## Key Decisions

1. **Dedicated Worker Thread:** Vosk is CPU-intensive and synchronous. We use a long-lived `std::thread` with bounded channels instead of `tokio::spawn_blocking` to ensure predictable performance and avoid executor starvation.
2. **Bounded Channels:** Interaction with the worker thread uses bounded channels. If the worker is overloaded, the system immediately falls back to the Agent Service to ensure the pilot's command is not lost.
3. **Session Isolation:** The grammar is locked at the moment of PTT start. Rapid re-presses or state changes during a transmission do not affect the current recognition session.
4. **Lazy Creation:** Recognizers are created lazily per `GrammarId` and reused with `reset()` to minimize initialization overhead.
5. **Core-Owned Fallback:** The Core owns the fallback logic, ensuring that even if the Launcher or UI is unresponsive, the voice pipeline remains functional.

## Modules

The implementation lives in `src/core/speech/`:

- `mod.rs`: Speech subsystem entry point.
- `backend.rs`: `RecognizerBackend` trait definition.
- `vosk_backend.rs`: Vosk implementation and worker thread logic.
- `orchestrator.rs`: Recognition lifecycle management.
- `grammar.rs`: Grammar loading and phrase generation.
- `audio_buffer.rs`: `AudioDualBuffer` implementation.
- `fallback.rs`: `AgentFallbackSender` logic.

## Grammar Pack Format

Grammar packs are generated from `intent_definitions/*.json`.

1. **Extraction:** Phrases are extracted from intent definitions.
2. **Normalization:** All phrases are converted to lowercase and stripped of special characters.
3. **JSON Generation:** Phrases are formatted into a Vosk-compatible JSON grammar list.
4. **Mapping:** The recognized text is mapped back to the `IntentId` using a reverse lookup table.

## Fallback Chain

Local recognition is the primary path, but the system gracefully degrades:

1. **Vosk Success:** Intent executed immediately.
2. **Vosk Unknown (`[unk]`):** Speech was heard but didn't match grammar. 24kHz audio sent to Agent Service.
3. **Vosk Timeout:** No result within the expected window. Handoff to Agent Service.
4. **System Overloaded:** Bounded channels full. Direct handoff to Agent Service.

## Testing Strategy

- **Unit Tests:** Mock backends to test `RecognitionOrchestrator` state transitions.
- **Integration Tests:** Use WAV fixtures (16kHz/24kHz) to verify end-to-end recognition accuracy against the Vosk backend.
- **Performance Benchmarks:** Measure recognition latency and CPU impact.
- **Note:** Tests requiring the heavy Vosk model are marked `#[ignore]` by default and run in specialized CI/CD jobs.

## Implementation Phases

1. **Phase 1:** Audio Dual Buffer & Trait Definition.
2. **Phase 2:** Vosk Worker & Grammar Manager.
3. **Phase 3:** Orchestrator & Fallback Sender.
4. **Phase 4:** Core Integration & PTT Wiring.
5. **Phase 5:** E2E Verification & Tuning.

## Known Limitations

- **Model Size:** Initial implementation uses the "small" Vosk model to conserve memory and disk space.
- **Hot-Reload:** Grammar changes require a core restart or a specific "reload" command; they are not live-patched during a transmission.
- **Session Isolation:** Only one recognition session can be active at a time per Core instance.
