# Numbered Callsign Prefix Normalization

## Purpose
Document how dynamic radio sessions support numbered callsign prefixes (for example, `arco one one`) without breaking parser precision or payload compatibility.

## Scope
- Dynamic radio sessions (`src/core/speech/radio_session.rs`)
- Structured parsing (`src/core/speech/command_parser.rs`)
- Shared payload assembly (`src/core/speech/structured_payload.rs`)

## Core model
`src/core/speech/callsign.rs` is the single normalization source.

It normalizes callsigns into:
- `base_token` (canonical text token used for grammar and parser prefix matching)
- `suffix` (optional numeric suffix, e.g. `"11"`)

It also converts spoken number words to suffix digits and accepts ICAO/plain variants (`tree/three`, `fore/four`, `fife/five`, `niner/nine`, `zero`).

## Grammar vs parser split
`radio_session.rs` builds two distinct prefix sets:
- **Grammar prefixes**: base token plus bounded numbered spoken variants from current context (`recipients_on_frequency` + player callsign)
- **Parser-known prefixes**: base tokens and resolver tokens only

This keeps Vosk matching practical while preventing over-broad parser acceptance.

## Payload compatibility invariant
`structured_payload.rs` enforces payload semantics for structured dispatch:
- `payload.recipient` = exact resolved callsign string (when unambiguous)
- `payload.recipient_class` = resolved class (`AWACS`, `Tanker`, etc.)

If numbered token+suffix does not resolve to a unique on-frequency recipient, payload marks ambiguity and dispatch falls back safely.

## Why this exists
Before this change, numeric suffix handling and payload assembly logic were split across paths, causing drift risk.

Now:
- callsign normalization is centralized,
- grammar/parser responsibilities are separated,
- payload semantics are shared across core and launcher.
