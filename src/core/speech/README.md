# Speech Module

## Purpose

Local speech recognition engine for DCS communication intent detection. This module provides low-latency, privacy-focused voice command processing using the Vosk engine, specifically optimized for naval aviation communication contexts.

## Public API / Entry Points

**`RecognitionOrchestrator`** — Primary high-level interface for the speech pipeline:
- `new()` — Create orchestrator with intent catalog and backend
- `on_ptt_start(recipient, grammar_json)` — Initialize a new recognition session
- `on_audio_chunk_24k(samples)` — Process incoming audio, handles resampling and buffering
- `on_ptt_release()` — End session and retrieve `RecognitionResult` (Dispatched, Fallback, or Error)

**`RecognizerBackend` trait** — Interface for pluggable recognition engines:
- `VoskInProcess` — Primary implementation using in-process Vosk library

## Key Types

- **`RecipientClass`** — Classification for grammar selection: ATC, Carrier, AWACS, Tanker, Flight, Crew, JTAC.
- **`RecognitionOutcome`** — Result from the backend: Intent, Unknown, Timeout, Overloaded, Error.
- **`SessionConfig`** — Parameters for a recognition session including grammar and unique ID.
- **`AudioChunk`** — Raw mono PCM16 audio at 16 kHz with timing metadata.

## Architecture

The module implements a dual-buffered processing pipeline:
1. **Ingress**: Raw 24 kHz audio is captured and stored in a ring buffer for potential fallback.
2. **Processing**: Audio is resampled to 16 kHz and streamed to the `RecognizerBackend`.
3. **Recognition**: Local engine (Vosk) matches speech against a context-specific grammar.
4. **Resolution**: If recognized, the orchestrator maps the result to a canonical intent ID.
5. **Fallback**: On failure or uncertainty, buffered 24 kHz audio is forwarded to the Agent Service.

See [architecture.md](./architecture.md) for detailed data flow and thread models.

## Dependencies

- `vosk` — Local speech recognition (optional, enabled via `vosk-recognition` feature)
- `tokio` — Async runtime and channel-based coordination
- `serde_json` — Grammar serialization
- `uuid` — Session identification

## Related

- **Architecture**: [Speech Architecture](./architecture.md)
- **Intent Definitions**: `intent_definitions/` (JSON source for grammars)
- **Contracts**: [Intent Definition Schema](../../../contracts/intent-definition.schema.json)
- **Parent Module**: [Core Module](../README.md)
