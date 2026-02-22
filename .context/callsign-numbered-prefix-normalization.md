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
- `suffix` (optional numeric suffix in **digits-only canonical form**, e.g. `"11"`, `"21"`)

It also converts spoken number words to suffix digits and accepts ICAO/plain variants (`tree/three`, `fore/four`, `fife/five`, `niner/nine`, `zero`).

### Canonical equivalence
The suffix is canonicalized as **digits-only** for comparison, so common DCS variants are equivalent:
- `uzi21` == `uzi 21` == `uzi 2-1`
- spoken `"two one"` resolves to suffix `"21"`

See:
- `normalize_callsign()` and `normalize_suffix_digits()` in `../src/core/speech/callsign.rs`
- `callsigns_equivalent()` in `../src/core/speech/callsign.rs`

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

### Who consumes what?
At tool execution time, the Core routes using `payload.recipient` (the real callsign string) and does **not** rely on `recipient_suffix` / `sender_suffix`.
Those suffix fields are currently used within the speech subsystem to resolve an exact on-frequency callsign and to drive ambiguity fallback.

Implication: changing the *canonical* suffix formatting is primarily an internal speech concern as long as `payload.recipient` remains stable.

## Risks
### Segmentation loss
Digits-only canonicalization intentionally makes `"2-1"` and `"21"` equivalent.
If a future integration treats hyphen segmentation as semantically meaningful, this could merge distinct labels.

Mitigation:
- Resolve to the **real** on-frequency callsign string (`payload.recipient`) for execution and display.
- When comparing suffixes, normalize with `normalize_suffix_digits()` rather than string-equality.

### Future consumers
If a future component starts consuming `payload.recipient_suffix` as a canonical value, it must assume digits-only and/or perform digits-only normalization.
If we need long-term stability for external consumers, prefer adding an explicit canonical field (e.g. `recipient_suffix_digits`) rather than relying on formatting of `recipient_suffix`.

## Why this exists
Before this change, numeric suffix handling and payload assembly logic were split across paths, causing drift risk.

Now:
- callsign normalization is centralized,
- grammar/parser responsibilities are separated,
- payload semantics are shared across core and launcher.
