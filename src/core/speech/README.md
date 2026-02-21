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

## Vosk Vocabulary Constraint

The Vosk small English model (`vosk-model-small-en-us-0.15`) can **only recognize words present in its ~152K-word vocabulary**. When grammar-constrained decoding is active, any phrase containing an out-of-vocabulary (OOV) word becomes a dead entry — it can never be recognized, silently breaking that voice command.

### How to check

Run the validation script before committing changes to intent definitions or grammar tokens:

```bash
node scripts/validate-vosk-grammar.mjs          # exit 0 = all good
node scripts/validate-vosk-grammar.mjs --verbose # show word counts and sources
```

The script checks all words from:
- Intent definition phrases and `parameter_grammar` (`intent_definitions/*.json`)
- Grammar token lists (`intent_definitions/_grammar_tokens.json`)
- Recipient map keys (`intent_definitions/_recipient_map.json`)

### Common workarounds for OOV words

The **preferred strategy** is to find a word in the vocabulary with **similar pronunciation** (phonetic substitute). This maximises recognition accuracy because Vosk's acoustic model will naturally match the pilot's speech to the substitute word.

| Problem | Strategy | Example | Why it works |
|---------|----------|---------|--------------|
| Slang/jargon not in vocab | **Phonetic substitute** (preferred) | `helo` /hiːloʊ/ → `hilo` /hiːloʊ/ | Identical sound — Vosk matches perfectly |
| Word not in vocab | **Phonetic substitute** | `spee` /spiː/ → `spree` /spriː/ | Very close sound — minimal acoustic distance |
| Compound word not in vocab | Split into separate words | `precontact` → `pre contact` | Both parts are in vocab |
| Abbreviation/acronym | Spell out with spaces | `rtb` → `r t b` | Individual letters are in vocab |
| Plural form missing | Use singular form | `chocks` → `chock` | Singular is in vocab, sounds nearly identical |

**How to find a phonetic substitute:**

1. Identify the pronunciation of the OOV word (e.g. `helo` = /hiːloʊ/)
2. Search the vocabulary for words with similar sounds: `grep "^hil" third_party/vosk-model-small-en-us-0.15/vocab/*.txt`
3. Pick the closest match — prioritise identical vowel sounds and stress patterns
4. Verify with `node scripts/validate-vosk-grammar.mjs`

> **Important:** A phonetic substitute does not need to share meaning with the original word — it only needs to share pronunciation. Vosk's grammar-constrained decoding will output the substitute when the pilot says the original word, and the intent system maps the phrase to the correct command regardless.

### Where the vocabulary file lives

```
third_party/vosk-model-small-en-us-0.15/vocab/vosk-model-small-en-us-0.15.txt
```

One word per line, lowercase. To check if a specific word is in the vocabulary:

```bash
grep -x "yourword" third_party/vosk-model-small-en-us-0.15/vocab/vosk-model-small-en-us-0.15.txt
```

### Data files with `_` prefix

Files in `intent_definitions/` prefixed with `_` are metadata files loaded by specific subsystems, **not** by the IntentCatalog scanner:

- `_grammar_tokens.json` — Token lists used by `GrammarManager` (cue words, slot introducers, number words, recipient names, callsigns)
- `_recipient_map.json` — Mappings used by `RecipientResolver` (callsigns, role tokens, class keywords → `RecipientClass`)

When adding new grammar tokens or recipient mappings, edit these JSON files and re-run the validation script.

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
