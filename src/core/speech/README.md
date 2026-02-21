# Speech Module

## Purpose

Local speech recognition engine for DCS communication intent detection. This module provides low-latency, privacy-focused voice command processing using the Vosk engine, specifically optimized for naval aviation communication contexts.

## Public API / Entry Points

**`IntentRecognitionPipeline`** — Top-level coordinator for PTT-driven speech recognition:
- `new(orchestrator, grammar_manager)` — Initialize the pipeline
- `on_press(radio_ctx)` → `PttPressOutcome` — Start a recognition session on PTT press
- `on_release(radio_ctx, runtime, validation_ctx)` → `PttReleaseOutcome` — Finalize recognition and dispatch intent on PTT release
- `on_audio_chunk_24k(samples)` — Feed audio into the active session

**`RecognitionOrchestrator`** — Core orchestration layer for the speech pipeline:
- `new()` — Create orchestrator with intent catalog and backend
- `on_ptt_start(recipient, grammar_json)` — Initialize a new recognition session
- `on_audio_chunk_24k(samples)` — Process incoming audio, handles resampling and buffering
- `on_ptt_release()` — End session and retrieve `RecognitionResult` (Dispatched, Fallback, or Error)

**`RecognizerBackend` trait** — Interface for pluggable recognition engines:
- `VoskInProcess` — Primary implementation using in-process Vosk library

## Key Types

- **`PttPressOutcome`** — Result of PTT press: `SessionStarted { recipient_class }`, `UnmappedCategory { category }`, `Error(String)`.
- **`PttReleaseOutcome`** — Result of PTT release: `Dispatched { intent_id, executed, blocked_reason }`, `Fallback`, `NoSession`, `Error(String)`.
- **`RadioContext`** — Radio state and context from `world_model.rs`, used for recipient resolution.
- **`RecipientClass`** — Classification for grammar selection: ATC, Carrier, AWACS, Tanker, Flight, Crew, JTAC, Ground.
- **`ParsedCommand`** — Output of `CommandParser` with recipient, sender, cue, command phrase, and appendices.
- **`StructuredCommand`** — Parsed voice command with extracted tokens and slot-introducer appendices.
- **`RecognitionOutcome`** — Result from the backend: Intent, Unknown, Timeout, Overloaded, Error.
- **`SessionConfig`** — Parameters for a recognition session including grammar and unique ID.
- **`AudioChunk`** — Raw mono PCM16 audio at 16 kHz with timing metadata.

## Architecture

The module implements a dual-layered pipeline architecture:

**Pipeline Layer** (`IntentRecognitionPipeline`) — PTT-driven coordination:
- Translates PTT press/release events into session lifecycle management
- Resolves `RadioContext` to `RecipientClass` for grammar selection
- Dispatches recognized intents via the tool bridge to the core runtime

**Orchestration Layer** (`RecognitionOrchestrator`) — Audio processing:
1. **Ingress**: Raw 24 kHz audio is captured and stored in a ring buffer for potential fallback.
2. **Processing**: Audio is resampled to 16 kHz and streamed to the `RecognizerBackend`.
3. **Recognition**: Local engine (Vosk) matches speech against a context-specific grammar.
4. **Structured Parsing**: Recognized text is parsed into `StructuredCommand` (recipient token, sender, cue, command phrase, appendices).
5. **Resolution**: `RecipientResolver` maps tokens to `RecipientClass`; `CommandParser` extracts command structure.
6. **Fallback**: On failure or uncertainty, buffered 24 kHz audio is forwarded to the Agent Service.

See [architecture.md](./architecture.md) for detailed data flow and thread models.
For structured command design details, see [docs/design/structured-commands.md](../../../docs/design/structured-commands.md).

## Sub-modules

- **`pipeline`** — `IntentRecognitionPipeline`, PTT event coordination and intent dispatch
- **`orchestrator`** — `RecognitionOrchestrator`, session and audio lifecycle management
- **`command_parser`** — `CommandParser` and `StructuredCommand`, syntactic command decomposition
- **`recipient_resolver`** — `RecipientResolver`, semantic token-to-class resolution
- **`grammar`** — Grammar management and JSON generation
- **`audio_buffer`** — Dual-buffered audio storage (24 kHz ring buffer + 16 kHz processing)
- **`resampler`** — 24 kHz → 16 kHz resampling
- **`worker`** — Vosk worker thread and `RecognizerBackend` trait implementation
- **`fallback`** — Agent Service fallback audio transmission

## Vosk Vocabulary & Grammar

For Vosk vocabulary constraints, OOV workarounds, phonetic substitutes, ICAO number pronunciation rules, and intent definition authoring guidelines, see the [Intent Definitions README](../../../intent_definitions/README.md).

## Dependencies

- `vosk` — Local speech recognition (optional, enabled via `vosk-recognition` feature)
- `tokio` — Async runtime and channel-based coordination
- `serde_json` — Grammar serialization
- `uuid` — Session identification

## Related

- **Architecture**: [Speech Architecture](./architecture.md)
- **Structured Commands Design**: [docs/design/structured-commands.md](../../../docs/design/structured-commands.md)
- **Intent Definitions**: `intent_definitions/` (JSON source for grammars)
- **Contracts**: [Intent Definition Schema](../../../contracts/intent-definition.schema.json)
- **Parent Module**: [Core Module](../README.md)
