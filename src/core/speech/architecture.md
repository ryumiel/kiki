# Speech Module Architecture

## Data Flow

The speech pipeline coordinates the journey from physical PTT press to canonical intent execution.

```text
PTT Press → resolve_channel_context() → RecipientClass
     ↓
on_ptt_start() → Create Session (UUID) → Load Grammar JSON
     ↓
Audio chunk (24k) → AudioDualBuffer (wired into SpeechOrchestrator)
     ├→ Store in Ring Buffer (24k, ~10s retention)
     └→ Resample to 16k → push_audio() → Vosk worker
                                ↓
PTT Release → on_ptt_release() → end_session()
     ↓
Outcome?
     ├→ Intent → resolve_phrase() → Success (Intent ID) → Execute VAICOM Intent
     └→ Unknown/Timeout/Error → send_fallback(audio_24k, FallbackContext) → Agent Service
```

## Thread Model

The speech module uses a hybrid concurrency model to balance async responsiveness with CPU-intensive recognition:

- **Main Tokio Runtime**: Hosts the `RecognitionOrchestrator`. Handles IPC, PTT events, and coordination.
- **Dedicated Worker Thread**: `VoskInProcess` spawns a dedicated native OS thread for the Vosk model. This prevents heavy speech recognition from blocking the async executor.
- **Communication**: Bounded `mpsc` channels route commands and audio chunks to the worker. `oneshot` channels return session handles and final outcomes.

## Grammar Lifecycle

Grammars are dynamic and context-sensitive:

1. **Definitions**: `intent_definitions/*.json` files define intents and their triggering phrases.
2. **Cataloging**: `IntentCatalog` loads these files into an immutable lookup structure.
3. **Selection**: On PTT press, the `RecipientClass` (e.g., ATC, Tanker) determines which intent set to use.
4. **Generation**: `GrammarManager` converts phrases into a JSON array for Vosk.
5. **Enforcement**: Vosk constrains recognition to the provided grammar, significantly improving accuracy for domain-specific terminology.

## Fallback Flow

When local recognition is insufficient, the system leverages cloud-based AI:

1. **Trigger**: `RecognitionOutcome` is `Unknown`, `Timeout`, `Overloaded`, or `Error`.
2. **Buffering**: `AudioDualBuffer` drains its 24 kHz ring buffer containing the full utterance.
3. **Context**: `FallbackContext` (defined in `src/core/speech/mod.rs`) captures session ID and recipient class for the Agent Service.
4. **Dispatch**: `AgentFallbackSender` spawns a fire-and-forget task.
5. **Transmission**: Audio + `FallbackContext` sent to Agent Service via WebSocket.
6. **Resolution**: Agent Service performs cloud recognition and sends a `tool_request` back to the Core's command port.

## Separability Boundary

The module is designed for backend substitutability via the `RecognizerBackend` trait. This allows swapping the in-process Vosk engine for a remote service or a different library without modifying the orchestrator logic.

## Vosk Library Configuration

The Vosk library path can be customized via the `VOSK_LIB_DIR` environment variable:

- **Default**: `third_party/vosk-win64-0.3.45` (Windows) or system library path (Linux)
- **Custom path**: Set `VOSK_LIB_DIR` to override the default location
- **Build integration**: `build.rs` reads `VOSK_LIB_DIR` and configures the linker accordingly
- **Gitignore**: Vosk library binaries are excluded from version control; see `.gitignore` for entries

This allows flexible deployment across different environments without modifying source code.
