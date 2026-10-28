# Intent Definitions

JSON intent definition files for the speech recognition grammar system. Each file defines a set of voice command phrases mapped to VAICOM intents for a specific recipient class.

## File Layout

| File | Purpose |
|------|---------|
| `atc.json`, `awacs.json`, `carrier.json`, etc. | Intent definitions per recipient class — loaded by `IntentCatalog` |
| `_grammar_tokens.json` | Token lists used by `GrammarManager` (cue words, slot introducers, number words, recipient names, callsigns) |
| `_recipient_map.json` | Mappings used by `RecipientResolver` (callsigns, role tokens, class keywords to `RecipientClass`) |
| `_phonetic_dictionary.json` | Common dictionary mapping intended words to Vosk-recognizable phonetic substitutes |
| `_example.json` | Template for adding new intent definitions |

Files prefixed with `_` are metadata files loaded by specific subsystems, **not** by the IntentCatalog scanner.

Recognition data outside this directory (for example `../intent-ux.json`) is not part of the catalog; the contracts registry in [../README.md](../README.md) states which surface owns each file.

COMMS entries without verified VAICOM message metadata remain recognizable but
return `NOT_IMPLEMENTED` in capabilities and dispatch without sending a command.
See [VAICOM wire semantics](../../docs/ipc/vaicom-dcs-udp.md#carrier-message-identity)
for the current carrier mapping coverage and source evidence.

## Vosk Vocabulary Constraint

The Vosk small English model (`vosk-model-small-en-us-0.15`) can **only recognize words present in its ~152K-word vocabulary**. When grammar-constrained decoding is active, any phrase containing an out-of-vocabulary (OOV) word becomes a dead entry — it can never be recognized, silently breaking that voice command.

### How to check

Run the validation script before committing changes to intent definitions or grammar tokens:

```bash
node scripts/validate-vosk-grammar.mjs          # exit 0 = all good
node scripts/validate-vosk-grammar.mjs --verbose # show word counts and sources
```

The script checks all words from:
- Intent definition phrases and `parameter_grammar` (`contracts/intents/*.json`)
- Grammar token lists (`contracts/intents/_grammar_tokens.json`)
- Recipient map keys (`contracts/intents/_recipient_map.json`)

### Common workarounds for OOV words

The **preferred strategy** is to find a word in the vocabulary with **similar pronunciation** (phonetic substitute). This maximises recognition accuracy because Vosk's acoustic model will naturally match the pilot's speech to the substitute word.

| Problem | Strategy | Example | Why it works |
|---------|----------|---------|--------------|
| Slang/jargon not in vocab | **Phonetic substitute** (preferred) | `helo` /hiːloʊ/ → `hilo` /hiːloʊ/ | Identical sound — Vosk matches perfectly |
| Word not in vocab | **Phonetic substitute** | `spee` /spiː/ → `spree` /spriː/ | Very close sound — minimal acoustic distance |
| Compound word not in vocab | Split into separate words | `precontact` → `pre contact` | Both parts are in vocab |
| Abbreviation/acronym | Spell out with spaces | `rtb` → `r t b` | Individual letters are in vocab |
| Plural form missing | Use singular form | `chocks` → `chock` | Singular is in vocab, sounds nearly identical |

When you find a phonetic substitute, **add it to `_phonetic_dictionary.json`** so other contributors can see the mapping and rationale.

**How to find a phonetic substitute:**

1. Identify the pronunciation of the OOV word (e.g. `helo` = /hiːloʊ/)
2. Search the vocabulary for words with similar sounds: `grep "^hil" third_party/vosk-model-small-en-us-0.15/vocab/*.txt`
3. Pick the closest match — prioritise identical vowel sounds and stress patterns
4. Add the mapping to `_phonetic_dictionary.json`
5. Verify with `node scripts/validate-vosk-grammar.mjs`

> **Important:** A phonetic substitute does not need to share meaning with the original word — it only needs to share pronunciation. Vosk's grammar-constrained decoding will output the substitute when the pilot says the original word, and the intent system maps the phrase to the correct command regardless.

### Where the vocabulary file lives

```
third_party/vosk-model-small-en-us-0.15/vocab/vosk-model-small-en-us-0.15.txt
```

One word per line, lowercase. To check if a specific word is in the vocabulary:

```bash
grep -x "yourword" third_party/vosk-model-small-en-us-0.15/vocab/vosk-model-small-en-us-0.15.txt
```

## ICAO Standard Number Pronunciation

All numbers in phrases **must be written as words, never as digits**. Vosk cannot recognize digit characters. Follow ICAO standard phraseology for how numbers are spoken in aviation communications.

### Single Digits

| Digit | ICAO Word | Vosk Phrase Word | Pronunciation |
|-------|-----------|------------------|---------------|
| 0 | zero | `zero` | ZEE-RO |
| 1 | one | `one` | WUN |
| 2 | two | `two` | TOO |
| 3 | tree | `tree` | TREE |
| 4 | fore | `fore` | FOW-ER |
| 5 | fife | `fife` | FIFE |
| 6 | six | `six` | SIX |
| 7 | seven | `seven` | SEV-EN |
| 8 | eight | `eight` | AIT |
| 9 | niner | `niner` | NIN-ER |

### Usage Rules

- **Individual digits**: Numbers are generally spoken digit-by-digit in aviation (e.g., heading 250 → "two fife zero"). Use ICAO forms: `tree` (3), `fore` (4), `fife` (5), `niner` (9)
- **Tactical terms**: Degree-based tactical terms use compound words (e.g., "thirty left go", "ninety right go") because that is how pilots naturally speak them
- **Distances**: Use individual ICAO digits for multi-digit distances (e.g., "one zero miles" for 10 miles, "tree miles" for 3 miles)
- **Playtime/duration**: Use individual ICAO digits (e.g., "playtime one fife minutes" for 15 minutes)
- **Decimal**: The decimal point is pronounced "decimal" or omitted when context is clear (e.g., 2.5 kilo → "two fife kilo")
- **Flight Levels**: "Flight Level" followed by ICAO digits (e.g., FL 180 → "flight level one eight zero")
- **Altitudes**: Spoken in thousands and hundreds (e.g., 3,400 → "tree thousand four hundred")

### Examples

| Wrong (digits) | Correct (ICAO words) | Context |
|----------------|----------------------|---------|
| `30 left go` | `thirty left go` | Tactical turn (compound) |
| `passing 2 5 kilo` | `two fife kilo` | Distance (individual ICAO digits) |
| `playtime 15 minutes` | `playtime one fife minutes` | Duration (individual ICAO digits) |
| `recon 10 miles` | `recon one zero miles` | Distance (individual ICAO digits) |
| `kick out to 5 miles` | `kick out to fife miles` | Distance (single ICAO digit) |
| `recon 3 miles` | `recon tree miles` | Distance (single ICAO digit) |
| `copy 9 line` | `copy niner line` | Brevity term (single ICAO digit) |

## Adding New Intents

1. Choose the correct recipient class file (or create a new one)
2. Add the intent with `id`, `description`, `phrases`, and `vaicom_slug`
3. Use only words — **never digits** in phrases
4. Check `_phonetic_dictionary.json` for known OOV word substitutes
5. Run `node scripts/validate-intent-contracts.mjs` to verify schema shape and cross-contract coverage
6. Run `node scripts/validate-vosk-grammar.mjs` to verify all phrase words are in the Vosk vocabulary
7. If validation fails, find a phonetic substitute and add it to `_phonetic_dictionary.json`

## Flight Phase Gating

Catalog intents may declare an optional `allowed_phases` array. Values must be the canonical PascalCase flight phase names used by the Core `FlightPhase` contract:

```json
"allowed_phases": ["Approach", "Landing"]
```

Valid values are `Startup`, `Taxi`, `Takeoff`, `Enroute`, `Bfm`, `Refuel`, `Approach`, `Landing`, and `Shutdown`. Omit `allowed_phases` for intents that are unrestricted by phase; do not use an empty array, duplicate phases, `Unknown`, or an empty string.

Phase gating is Core-owned post-recognition validation. Grammar selection does not change, and `SYS.*` intents are not part of this catalog metadata path. When an annotated catalog intent passes the existing input, radio, recipient, and ground gates but the current confident flight phase is outside the allow-list, Core returns `PHASE_BLOCKED`. Low-confidence phase data, stale DCS Lua source state, and missing or non-finite IAS in the latest DCS Lua update fail open for this gate.

The first rollout is intentionally limited to:

- `COMMS.ATC_REQUEST_TAXI_TO_RUNWAY`: `Startup`, `Taxi`
- `COMMS.ATC_REQUEST_TAXI_FOR_TAKEOFF`: `Startup`, `Taxi`
- `COMMS.ATC_REQUEST_TAKEOFF`: `Startup`, `Taxi`, `Takeoff`
- `COMMS.ATC_TOWER_REQUEST_TAKEOFF`: `Startup`, `Taxi`, `Takeoff`
- `COMMS.ATC_REQUEST_LANDING`: `Approach`, `Landing`
- `COMMS.BALL_CALL`: `Approach`, `Landing`
- `COMMS.CARRIER_CALL_BALL`: `Approach`, `Landing`

## Related

- **Speech Module**: [kiki-speech/README.md](../../crates/kiki-speech/README.md)
- **Structured command and addressing behavior**: [crates/kiki-speech/architecture.md](../../crates/kiki-speech/architecture.md)
- **Intent Definition Schema**: [contracts/intent-definition.schema.json](../intent-definition.schema.json)
