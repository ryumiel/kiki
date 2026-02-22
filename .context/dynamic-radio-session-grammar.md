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

`src/core/speech/radio_session.rs` is shared by both:

- `src/core/speech/actor.rs` (live launcher path)
- `src/core/speech/pipeline.rs` (core pipeline path)

This avoids duplicated session grammar logic.

### Grammar composition

Session grammar includes:

- `<message>`
- `<recipient> <message>`
- `<recipient> <sender> <message>`
- `[unk]`

Message phrases are sourced from relevant class grammar(s), deduped and normalized.
Recipient tokens come from `recipients_on_frequency` plus resolver-known tokens.
Sender tokens are derived from player callsign token.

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
