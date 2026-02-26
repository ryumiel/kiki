# Dynamic Radio Session Grammar

## Purpose

Document the live PTT radio recognition flow after the dynamic grammar integration, including current guardrails and known limitation.

## Current implementation

### Live path (launcher)

- `src/ui-desktop/main.rs` starts/stops local recognition via `SpeechHandle`.
- `src/core/speech/actor.rs` handles `press/release` in the actor loop.
- On radio PTT press (`RadioContext.frequency_mhz.is_some()`), actor builds structured dynamic session config via:
  - `src/core/speech/radio_session.rs::build_radio_session_start_config()`
- Actor starts recognition with:
  - `RecognitionOrchestrator::on_ptt_start_structured_async(...)`

### Shared core helper

`src/core/speech/radio_session.rs` provides `build_radio_session_start_config()`, an orchestrator function decomposed into private helpers (`build_recipient_prefixes`, `build_sender_prefixes`, `build_class_grammar_phrases`, `build_require_explicit_recipient`). It is called from `src/core/speech/actor.rs` (production PTT path via `SpeechHandle`).

### Grammar composition

Session grammar includes:

- `<message>`
- `<recipient> <message>`
- `<recipient> <sender> <message>`
- `[unk]`

Message phrases are sourced from relevant class grammar(s), deduped and normalized.
Recipient tokens come from two sources: context-derived prefixes (built dynamically from `recipients_on_frequency`) and resolver-injected role tokens (e.g., "chief"/"sarge" for GroundCrew).
Sender tokens are derived from player callsign token.

### Context-derived prefix class map

Grammar prefix resolution uses a two-level lookup:

1. **Primary**: `build_prefix_class_map()` constructs a `HashMap<String, RecipientClass>` from on-frequency recipients. Each callsign's normalized base token maps to its class (from the category field). GroundCrew entries are excluded — their callsign tokens are not natural spoken prefixes. Multi-word callsigns (e.g., "Batumi Tower") also insert a first-word shortcut ("batumi" → ATC).
2. **Fallback**: `RecipientResolver.resolve()` handles resolver-injected tokens (e.g., "chief"/"sarge" for GroundCrew).

A shared helper `resolve_prefix_class()` is used at three call sites: prefix filter (line 76), injection loop (line 91), and per-class partition (line 144). This means dynamic callsigns (Flight wingmen like "Dodge2-1", JTAC controllers like "Axe") now survive prefix filtering without needing entries in `_recipient_map.json`.

### Disambiguation behavior

- `require_explicit_recipient = context.recipients_on_frequency.len() > 1`
- If multiple recipients are on-frequency and no recipient token is parsed, structured finalize falls back instead of silently dispatching to one target.

### Runtime visibility

On dynamic radio press, actor logs at info level:

- grammar phrase count
- first 10 generated phrases
- fallback class
- recipient count on tuned frequency

## Related recipient resolution updates

`src/core/world_model.rs` now:

- excludes current player by `unit_id`
- matches `altfreq` in addition to primary `freq`
- keeps ambiguous contexts explicit via `recipients_on_frequency`

## Known limitation

Spoken numeric callsign suffix normalization in recipient/sender prefixes is still incomplete for phrases like:

- recipient: `arco one one`
- sender: `colt one`

Base-token forms (`arco`, `colt`) are supported and covered by current dynamic grammar tests.

## Tests added

- Actor guard test capturing grammar content:
  - `src/core/speech/actor.rs`
- Catalog path resolver guard test:
  - `src/core/intents/catalog.rs`
- Dynamic WAV integration tests:
  - `src/core/speech/integration_tests.rs`
- Fixture generation entries:
  - `test-data/speech-fixtures/generate_phrases.ps1`
