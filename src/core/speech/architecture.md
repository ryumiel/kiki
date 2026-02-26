# Speech Module Architecture

## Data Flow

The speech pipeline coordinates the journey from physical PTT press to canonical intent execution.

```text
PTT Press → IntentRecognitionPipeline.on_press(radio_ctx)
     ↓
WorldModel.resolve_radio_context() → RadioContext
     ↓
RadioContext.recipient_class() → RecipientClass
     ↓
RecognitionOrchestrator.on_ptt_start() → Create Session (UUID) → Load Grammar JSON
     ↓
Audio chunk (24k) → IntentRecognitionPipeline.on_audio_chunk_24k(samples)
     ├→ Store in Ring Buffer (24k, ~10s retention)
     └→ Resample to 16k → push_audio() → Vosk worker
                                ↓
PTT Release → IntentRecognitionPipeline.on_release(radio_ctx, runtime, validation_ctx)
     ↓
RecognitionOrchestrator.on_ptt_release() → end_session() → RecognitionResult
     ↓
Outcome?
     ├→ Intent/Parameter/Structured → CommandParser → StructuredCommand
     │    ↓
     │    RecipientResolver.resolve(token) → RecipientClass
     │    ↓
     │    Dispatch via tool_bridge → VAICOM Intent Execution
     └→ Unknown/Timeout/Error → send_fallback(audio_24k, FallbackContext) → Agent Service
```

## Thread Model

The speech module uses a hybrid concurrency model to balance async responsiveness with CPU-intensive recognition:

- **Main Tokio Runtime**: Hosts the `RecognitionOrchestrator`. Handles IPC, PTT events, and coordination.
- **Audio Ingest Worker Thread**: Wrappers should enqueue PCM chunks into a dedicated blocking worker (`AudioIngestWorker`) instead of calling `IntentRecognitionPipeline::on_audio_chunk_24k()` from Tokio tasks.
- **Dedicated Worker Thread**: `VoskInProcess` spawns a dedicated native OS thread for the Vosk model. This prevents heavy speech recognition from blocking the async executor.
- **Communication**: Bounded `mpsc` channels route commands and audio chunks to the worker. `oneshot` channels return session handles and final outcomes.

Current backend control APIs (`start_session`, `swap_grammar`, `partial_result`, `end_session`) use blocking channel operations internally. Calling the pipeline directly from Tokio runtime threads can panic under load; enqueue-only ingestion avoids that until the planned async backend/orchestrator refactor is complete.

## Pipeline Layer

The `IntentRecognitionPipeline` sits above `RecognitionOrchestrator` as a PTT-event coordinator:

- **on_press(radio_ctx)**: Extracts `RecipientClass` from radio context, initializes a new orchestrator session, returns `PttPressOutcome::SessionStarted` or error.
- **on_audio_chunk_24k(samples)**: Routes audio to the active orchestrator session if one is running.
- **on_release(radio_ctx, runtime, validation_ctx)**: Finalizes orchestrator session, parses result via `CommandParser` and `RecipientResolver`, constructs a `ToolRequest`, and dispatches via the tool bridge. Returns `PttReleaseOutcome` indicating success, fallback, or error.

The pipeline decouples PTT event handling from audio processing, making it testable and reusable across UI and headless contexts.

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

## Structured Command Parsing

When an intent is recognized (especially for parameterized or structured commands), the text is parsed to extract semantic components:

1. **CommandParser** — Syntactic decomposition of raw Vosk output:
   - Extracts **recipient token** (e.g., "magic", "awacs", "tower")
   - Extracts **sender token** (e.g., "springfield 11") — only in non-VSPX mode
   - Extracts **cue word** (e.g., "engage", "attack") for combat-action semantics
   - Extracts **command phrase** — core text matched against intent catalog
   - Extracts **appendices** — slot-introducer phrases (e.g., "from the north", "with mavericks")

2. **RecipientResolver** — Semantic resolution from tokens to RecipientClass:
   - Priority order: exact callsign (texaco → Tanker) → role token (tower → ATC) → class keyword (atc → ATC)
   - Provides `all_tokens()` for parser configuration
   - Primary role: post-recognition token resolution in CommandParser
   - Fallback role: grammar prefix classification when primary context-derived map does not match

3. **Dispatch** — Pipeline constructs a `ToolRequest` payload with all parsed fields and dispatches via tool bridge.

For detailed design and examples, see [docs/design/structured-commands.md](../../../docs/design/structured-commands.md).

## Components

**Core Orchestration:**
- `IntentRecognitionPipeline` — Top-level PTT event coordinator; delegates audio and recognition to `RecognitionOrchestrator`
- `RecognitionOrchestrator` — Session lifecycle, audio buffering, and Vosk integration
- `RecognizerBackend` trait + `VoskInProcess` — Speech recognition engine abstraction

**Audio Processing:**
- `AudioDualBuffer` — Ring buffer (24 kHz) + processing buffer (16 kHz resampled)
- `Resampler` — 24 kHz → 16 kHz conversion via `src` crate

**Grammar & Intent Catalog:**
- `GrammarManager` — JSON grammar generation from intent definitions
- `IntentCatalog` — Intent definition loader and lookup
- Context-derived prefix class map — Dynamic callsign → class resolution built from on-frequency recipients

**Structured Parsing:**
- `CommandParser` — Syntactic decomposition (recipient, sender, cue, command phrase, appendices)
- `RecipientResolver` — Semantic token → RecipientClass resolution
- `StructuredCommand` — Parsed output type with extracted fields

**Outcome Types:**
- `PttPressOutcome::SessionStarted { recipient_class }` — Session successfully started
- `PttPressOutcome::UnmappedCategory { category }` — Radio context category not recognized
- `PttReleaseOutcome::Dispatched { intent_id, executed, blocked_reason }` — Intent dispatched and executed
- `PttReleaseOutcome::Fallback` — Audio sent to Agent Service for cloud recognition
- `PttReleaseOutcome::NoSession` — No active session on release
- `RecognitionResult` enum: `Dispatched(intent_id)`, `DispatchedWithParameter { intent_id, parameter }`, `DispatchedStructured { intent_id, resolved_class, command }`, `Fallback`, `Error(String)`

## Separability Boundary

The module is designed for backend substitutability via the `RecognizerBackend` trait. This allows swapping the in-process Vosk engine for a remote service or a different library without modifying the orchestrator logic.

## Vosk Library Configuration

The Vosk library path can be customized via the `VOSK_LIB_DIR` environment variable:

- **Default**: `third_party/vosk-win64-0.3.45` (Windows) or system library path (Linux)
- **Custom path**: Set `VOSK_LIB_DIR` to override the default location
- **Build integration**: `build.rs` reads `VOSK_LIB_DIR` and configures the linker accordingly

This allows flexible deployment across different environments without modifying source code.
