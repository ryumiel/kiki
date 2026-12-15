# Speech Module

## Purpose

Local speech recognition engine for DCS communication intent detection. This module provides low-latency, privacy-focused voice command processing using the Vosk engine, specifically optimized for naval aviation communication contexts.

## Public API / Entry Points

**`SpeechHandle`** (`actor.rs`) — Production PTT entry point; owns orchestrator on a dedicated actor task:
- `new(orchestrator, grammar_manager, session_timeout, audio_rx_16k)` — Initialize the speech actor
- `press(radio_ctx)` → `PttPressOutcome` — Start a recognition session on PTT press
- `release()` → `RecognitionResult` — Finalize recognition on PTT release
- 24 kHz audio arm (`audio_rx`) — Stores in fallback ring buffer via `on_audio_chunk_24k_only`
- 16 kHz audio arm (`audio_rx_16k`) — VAD + Vosk recognition via `on_audio_chunk_16k_async`
- `is_session_active()` → `bool` — Check if a recognition session is running
- `health_check()` → `Result<BackendHealthStatus, SpeechError>` — Probe backend readiness (`Err(SpeechError::ActorOffline)` = actor offline)

**`PttDispatcher`** (`ptt_dispatcher.rs`) — High-level dispatch orchestrator:
- `new(core_runtime, validation_source, context_id)` — Create dispatcher with executor, validation source, and caller context
- `dispatch(result, radio_context)` → `DispatchOutcome` — Dispatch a recognition result through the tool request pipeline

**`dispatch_tool_request()`** (`dispatch.rs`) — ToolRequest construction and dispatch via `IntentExecutor` trait:
- Takes the executor, validation context, intent ID, payload, context ID, optional trace ID and local PTT audience
- Returns `ToolDispatchResult { intent_id, outcome, executed, blocked_reason }`. Use `outcome` to distinguish admission from completion. Only responses without an explicit outcome fall back to `executed`.

**`RecognitionOrchestrator`** — Core orchestration layer for the speech pipeline:
- `new()` — Create orchestrator with intent catalog and backend
- `on_ptt_start_async(mode)` — Initialize a new recognition session using per-class, universal, or structured mode
- `on_audio_chunk_24k_only(samples)` — Store 24 kHz audio in fallback ring buffer only
- `on_audio_chunk_16k_async(samples)` — VAD pre-filter + push to Vosk recognition (16 kHz path)
- `on_ptt_release_async()` — End session and retrieve `RecognitionResult`

**`RecognizerBackend` trait** — Interface for pluggable recognition engines:
- `VoskInProcess` — Primary implementation using in-process Vosk library
- control-plane methods return typed `SpeechError` failures rather than stringly-typed errors
- `health_check()` → `BackendHealthStatus` — Default returns `Healthy`; `VoskInProcess` probes the worker thread

**`validate_vosk_prerequisites()`** (`vosk_preflight.rs`) — Pre-flight filesystem validation:
- Hard gate on model directory existence; advisory sentinel file checks
- Returns `Ok(())` or `Err(reason)` with actionable message

**`resolve_model_path()`** (`mod.rs`) — Resolves the Vosk model directory path from workspace config

## Key Types

- **`PttPressOutcome`** — Result of PTT press: `SessionStarted { recipient_class, session_id }`, `UnmappedCategory { category }`, `Error(String)`. Defined in `lib.rs`.
- **`ptt_dispatcher::DispatchOutcome`** — High-level dispatch result: `Queued { intent_id }`, `Executed { intent_id }`, `Blocked { intent_id, blocked_reason }`, `AmbiguousRecipient { candidates }`, `NoMatch`, `Error(String)`.
- **`ToolDispatchResult`** — Result of low-level ToolRequest dispatch: `{ intent_id, outcome, executed, blocked_reason }`. Defined in `speech::dispatch`.
- **`RadioContext`** — Radio state and context from `world_model.rs`, used for recipient resolution.
- **`RecipientClass`** — Classification for grammar selection: ATC, Carrier, AWACS, Tanker, Flight, GroundCrew, JTAC, Jester.
- **`ParsedCommand`** — Output of `CommandParser` with recipient, sender, cue, command phrase, and appendices.
- **`StructuredCommand`** — Parsed voice command with extracted tokens and slot-introducer appendices.
- **`RecognitionOutcome`** — Result from the backend: Intent, Unknown, Timeout, Overloaded, Error.
- **`BackendHealthStatus`** — Health probe result: `Healthy` or `Unavailable { reason }`. Defined in `speech::mod`.
- **`SessionConfig`** — Parameters for a recognition session including grammar and unique ID.
- **`AudioChunk`** — Raw mono PCM16 audio at 16 kHz with timing metadata.

## Architecture

The module implements a layered architecture:

**Actor Layer** (`SpeechHandle` / `run_actor()`) — Production PTT coordination:
- Translates PTT press/release events into session lifecycle management
- Resolves `RadioContext` to `RecipientClass` for grammar selection via `radio_session.rs`
- Returns `RecognitionResult` to caller; dispatch handled by speech::ptt_dispatcher (PttDispatcher)

**Orchestration Layer** (`RecognitionOrchestrator`) — Audio processing:
1. **24 kHz Ingress**: Raw 24 kHz audio is stored in a ring buffer for potential fallback.
2. **16 kHz Ingress**: Pre-resampled 16 kHz audio passes through VAD pre-filter and is streamed to the `RecognizerBackend`.
3. **Recognition**: Local engine (Vosk) matches speech against a context-specific grammar.
4. **Structured Parsing**: Recognized text is parsed into `StructuredCommand` (recipient token, sender, cue, command phrase, appendices).
5. **Resolution**: `RecipientResolver` maps tokens to `RecipientClass`; `CommandParser` extracts command structure.
6. **Fallback**: On failure or uncertainty, buffered 24 kHz audio is forwarded to Rio.

See [architecture.md](./architecture.md) for detailed data flow, thread models,
recipient-addressing rules, structured command handling, and the implemented
speech health gate. Superseded design drafts were removed during
documentation cleanup and now live only in git history.

## Sub-modules

- **`actor`** — `SpeechHandle` / `run_actor()`, production PTT entry point
- **`ptt_dispatcher`** — `PttDispatcher`, high-level dispatch orchestrator (RecognitionResult → DispatchOutcome)
- **`dispatch`** — `dispatch_tool_request()`, `IntentExecutor` trait, and `ToolDispatchResult`, ToolRequest construction
- **`session_state`** — session lifecycle types extracted from orchestrator
- **`finalizer`** — `SessionFinalizer`, session finalization logic extracted from orchestrator
- **`rio_audio_router`** — `RioAudioRouter`, fallback audio routing guard
- **`vad`** — Adaptive Voice Activity Detection pre-filter (`VadState` with EMA noise tracking, `rms_energy`)
- **`metrics`** — `SessionMetrics` and `SessionOutcome` for session observability
- **`vosk_preflight`** — Pre-flight Vosk model directory validation (`validate_vosk_prerequisites()`)
- **`test_helpers`** — shared test infrastructure (MockBackend, SlowBackend, CapturingBackend, ConfigurableBackend, FailingHealthBackend, catalog factories) — `#[cfg(test)]` only
- **`universal_resolver`** — `UniversalResolver`, standalone transcript resolution (recipient + intent matching)
- **`radio_session`** — `build_radio_session_start_config()`, dynamic structured grammar session setup
- **`orchestrator`** — `RecognitionOrchestrator`, session and audio lifecycle management
- **`structured_payload`** — `build_dispatch_payload()`, constructs dispatch payload from recognition result and radio context
- **`command_parser`** — `CommandParser` and `StructuredCommand`, syntactic command decomposition
- **`recipient_resolver`** — `RecipientResolver`, semantic token-to-class resolution
- **`grammar`** — Grammar management and JSON generation
- **`audio_buffer`** — 24 kHz ring buffer for fallback audio (pure storage, no resampling)
- **`resampler`** — 24 kHz → 16 kHz polyphase FIR decimation (anti-aliased, 18-tap Kaiser-windowed sinc)
- **`worker`** — Vosk worker thread and `RecognizerBackend` trait implementation

## Vosk Vocabulary & Grammar

For Vosk vocabulary constraints, OOV workarounds, phonetic substitutes, ICAO number pronunciation rules, and intent definition authoring guidelines, see the [Intent Definitions README](../../contracts/intents/README.md).

## Quickstart

Run `cargo test -p kiki-speech --no-default-features` from the workspace root
to exercise the crate without the native Vosk backend. The default build
enables `vosk-recognition`. For that path, follow the
[setup guide](../../docs/getting-started.md) and run `cargo test -p kiki-speech`
with the native library available.

## Dependencies

- `vosk` — Local speech recognition (optional, enabled via `vosk-recognition` feature)
- `tokio` — Async runtime and channel-based coordination
- `serde_json` — Grammar serialization
- `uuid` — Session identification

## Related

- **Architecture**: [Speech Architecture](./architecture.md)
- **Audio ingest, backpressure, VAD, timeout, and fixture guidance**: [Speech Audio Pipeline](./audio-pipeline.md)
- **Dynamic radio grammar and numbered callsigns**: [Radio Session Grammar](./radio-session-grammar.md)
- **Recognizer Deep Dive**: [Vosk Intent Recognizer](./vosk-intent-recognizer.md)
- **Recipient addressing, structured parsing, and health gate**: [Speech Architecture](./architecture.md)
- **Vosk vocabulary and grammar authoring**: [Intent Definitions README](../../contracts/intents/README.md)
- **Intent Definitions**: `contracts/intents/` (JSON source for grammars)
- **Contracts**: [Intent Definition Schema](../../contracts/intent-definition.schema.json)
- **Parent Module**: [Core Module](../kiki-core/src/README.md)
