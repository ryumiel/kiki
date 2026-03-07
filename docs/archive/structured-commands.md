# Design: Structured Voice Command Parsing

> **Status:** Archived design record. Active structured-command behavior now
> lives in [../../crates/kiki-speech/architecture.md](../../crates/kiki-speech/architecture.md).
> **Implementation:** `crates/kiki-speech/src/command_parser.rs`, `crates/kiki-speech/src/recipient_resolver.rs`, `crates/kiki-speech/src/grammar.rs`, `crates/kiki-speech/src/orchestrator.rs`
> **Priority:** HIGH
> **Component:** crates/kiki-speech

## Problem

The current speech recognition pipeline requires the pilot to pre-select a recipient
by pressing a specific PTT button (e.g., "ATC PTT", "Flight PTT"). This maps directly
to a `RecipientClass` which constrains the Vosk grammar to only that class's phrases.

This approach has two limitations:

1. **Button fatigue** — The pilot must remember which button activates which recipient
   class, multiplying the cognitive load during high-workload situations.
2. **No intra-utterance addressing** — The pilot cannot say *"Batumi Tower, request
   takeoff"* on a single generic PTT; the recipient must be selected out-of-band.

Structured command parsing introduces a **universal PTT mode** that allows the pilot
to address any recipient within a single natural utterance, following the NATO/aviation
radio protocol:

```
[recipient], [sender*], [cue] command [appendices]
```

`*` sender is optional in practice (DCS context provides aircraft callsign).

## Command Format

### Syntax

```
<address_segment> , <body_segment>
```

| Field        | Required | Description                                                   |
|--------------|----------|---------------------------------------------------------------|
| `recipient`  | Yes      | Addressee: known callsign, class name, or role token          |
| `sender`     | No       | Caller's callsign (omitted if context-supplied)               |
| `cue`        | No       | Spoken pause marker ("go ahead", "this is") before the body  |
| `command`    | Yes      | The primary intent phrase from the intent catalog             |
| `appendices` | No       | Optional qualifiers following the command                     |

### Token Grammar

The `CommandParser` splits an utterance into two segments at the first detected
address/body boundary (comma, pause, or separator token):

```
"Batumi Tower, request takeoff"
 ─────┬──────  ───────┬───────
  recipient          body
```

The body is matched against a **greedy longest-prefix** scan of catalog phrases to
find the `command` token. Any remaining text after the matched prefix is treated as
`appendices`.

### Examples

| Utterance                                                              | Recipient         | Command              | Appendix                           |
|------------------------------------------------------------------------|-------------------|----------------------|------------------------------------|
| `"AWACS, request picture"`                                             | AWACS             | `request picture`    | —                                  |
| `"Magic, bogey dope"`                                                  | AWACS (callsign)  | `bogey dope`         | —                                  |
| `"Springfield, close formation"`                                       | Flight (alias)    | `close formation`    | —                                  |
| `"Two, engage air defenses from the north with mavericks"`             | Flight (Two)      | `engage air defenses`| `from the north with mavericks`    |
| `"Request takeoff"`                                                    | — (no recipient)  | `request takeoff`    | —                                  |
| `"Batumi Tower, request takeoff"`                                      | ATC               | `request takeoff`    | —                                  |
| `"Texaco, request refuel"`                                             | Tanker (callsign) | `request refuel`     | —                                  |
| `"Batumi Tower, tune radio one two seven point five"`                  | ATC               | `tune radio`         | `one two seven point five`         |

## Architecture

### Components

```
┌─────────────────────────────────────────────────────────────────────┐
│                       RecognitionOrchestrator                       │
│                                                                     │
│  on_ptt_start(universal=true)                                       │
│      │                                                              │
│      ▼                                                              │
│  GrammarManager::get_universal_grammar_json()                       │
│      │  (all-class phrases + recipient tokens + [unk])              │
│      ▼                                                              │
│  RecognizerBackend::start_session()  ◄── audio chunks               │
│      │                                                              │
│  on_ptt_release()                                                   │
│      │                                                              │
│      ▼                                                              │
│  finalize_command_session()                                         │
│      │                                                              │
│      ├─► CommandParser::parse(raw_text)                             │
│      │       │                                                      │
│      │       ▼                                                      │
│      │   ParsedCommand { recipient_token, body }                    │
│      │       │                                                      │
│      │       ▼                                                      │
│      ├─► RecipientResolver::resolve(recipient_token)                │
│      │       │                                                      │
│      │       ▼                                                      │
│      │   RecipientClass  (ATC, Tanker, Flight, …)                   │
│      │       │                                                      │
│      │       ▼                                                      │
│      ├─► IntentCatalog::resolve_phrase(class, body_command)         │
│      │       │                                                      │
│      │       ▼                                                      │
│      └─► RecognitionResult::DispatchedStructured {                  │
│              intent_id, recipient_class, appendix                   │
│          }                                                          │
└─────────────────────────────────────────────────────────────────────┘
```

### New Modules

#### `command_parser.rs` — Syntactic Parser

Responsibility: split a raw transcript into `(recipient_token, body)` and then
split `body` into `(command_phrase, appendix)` using greedy longest-prefix matching
against the catalog.

```rust
pub struct ParsedCommand {
    /// The address token as spoken (e.g., "batumi tower", "texaco", "flight")
    pub recipient_token: String,
    /// The matched catalog phrase (e.g., "request takeoff")
    pub command_phrase: String,
    /// Remaining text after the command phrase (e.g., "one two seven point five")
    pub appendix: Option<String>,
}

pub struct CommandParser {
    /// All known phrases across every RecipientClass, for longest-prefix scan
    all_phrases: Vec<String>,
}

impl CommandParser {
    pub fn new(catalog: &IntentCatalog) -> Self;
    pub fn parse(&self, raw_text: &str) -> Option<ParsedCommand>;
}
```

**Parsing algorithm:**

1. Normalise input to lowercase, strip punctuation.
2. Split at the first address/body boundary token (`,`, `go ahead`, `this is`,
   `over`). Left side is `recipient_token`, right side is `body`.
3. Strip optional sender and cue tokens from `body`.
4. Greedy scan `body` against all catalog phrases sorted longest-first. The
   longest matching prefix is `command_phrase`; the remainder is `appendix`.
5. Return `None` if no valid split or no catalog phrase matched.

#### `recipient_resolver.rs` — Semantic Mapper

Responsibility: map a free-text recipient token to a `RecipientClass`.

```rust
pub struct RecipientResolver {
    /// Static callsign-to-class mapping built from DCS telemetry + config
    known_callsigns: HashMap<String, RecipientClass>,
    /// Fallback class-name tokens ("tower" → ATC, "texaco" → Tanker, …)
    role_tokens: HashMap<String, RecipientClass>,
}

impl RecipientResolver {
    pub fn new(catalog: &IntentCatalog) -> Self;
    /// Resolve a spoken recipient token to its RecipientClass.
    /// Returns None if the token is unrecognised.
    pub fn resolve(&self, token: &str) -> Option<RecipientClass>;
    /// Return all known recipient tokens (used to build the universal grammar).
    pub fn all_tokens(&self) -> Vec<String>;
}
```

**Resolution order:**

1. Exact match in `known_callsigns` (e.g., "Batumi Tower" from DCS ATC list).
2. Prefix/role match in `role_tokens` (e.g., "tower" → ATC, "approach" → ATC,
   "texaco" → Tanker, "shell" → Tanker, "overlord" → AWACS).
3. Generic class name match ("atc", "flight", "crew", "jtac", "carrier",
   "awacs", "tanker").
4. Returns `None` → caller falls back to Agent Service.

#### Enhanced `grammar.rs` — Universal Grammar Mode

`GrammarManager` gains a `universal_grammar_json` field built at construction
time. This is the union of:

- All phrases from every `RecipientClass` (lowercased).
- All recipient tokens from `RecipientResolver` (callsigns + role tokens).
- The `[unk]` fallback token.

```rust
impl GrammarManager {
    pub fn get_universal_grammar_json(&self) -> &str;
}
```

The universal grammar is pre-serialised to a JSON string at startup and cached,
keeping `on_ptt_start` latency to zero.

#### Enhanced `orchestrator.rs` — Universal Mode Integration

`RecognitionOrchestrator` gains:

```rust
pub struct RecognitionOrchestrator {
    // existing fields …
    command_parser: CommandParser,
    recipient_resolver: RecipientResolver,
}
```

`on_ptt_start` accepts an `Option<RecipientClass>` parameter:

- `Some(class)` → existing targeted mode (unchanged behaviour).
- `None` → universal mode: use `get_universal_grammar_json()` and set
  `active_session.universal = true`.

`finalize_command_session` is extended:

- If `universal == false`: existing path (phrase lookup by pre-known class).
- If `universal == true`:
  1. Call `CommandParser::parse(raw_text)`.
  2. Call `RecipientResolver::resolve(recipient_token)` → `RecipientClass`.
  3. Call `IntentCatalog::resolve_phrase(class, command_phrase)` → `intent_id`.
  4. Return `RecognitionResult::DispatchedStructured { intent_id, recipient_class, appendix }`.
  5. On any resolution failure → fallback to Agent Service.

`RecognitionResult` gains a new variant:

```rust
pub enum RecognitionResult {
    Dispatched(String),
    DispatchedWithParameter { intent_id: String, parameter: String },
    DispatchedStructured {
        intent_id: String,
        recipient_class: RecipientClass,
        appendix: Option<String>,
    },
    Fallback,
    Error(String),
}
```

## Flow Diagram

```
PTT Press (universal mode)
        │
        ▼
GrammarManager::get_universal_grammar_json()
        │
        ▼
RecognizerBackend::start_session(universal_grammar)
        │
   [audio chunks]
        │
        ▼
RecognizerBackend::end_session() → RecognitionOutcome::Intent { raw_text }
        │
        ▼
CommandParser::parse(raw_text)
   ├── None ──────────────────────────────────────────► Fallback
   └── Some(ParsedCommand { recipient_token, command_phrase, appendix })
        │
        ▼
RecipientResolver::resolve(recipient_token)
   ├── None ──────────────────────────────────────────► Fallback
   └── Some(RecipientClass)
        │
        ▼
IntentCatalog::resolve_phrase(class, command_phrase)
   ├── None ──────────────────────────────────────────► Fallback
   └── Some(intent_id)
        │
        ▼
RecognitionResult::DispatchedStructured {
    intent_id,
    recipient_class,
    appendix,        ← None, or text for parameterized dispatch
}
```

## Recipient Resolution

`RecipientResolver` maps a spoken token to a [`RecipientClass`](../../crates/kiki-speech/src/lib.rs)
using three ordered lookup tables:

1. **Known callsigns** — static table of canonical tanker/AWACS callsigns:

   | Token      | Class    |
   |------------|----------|
   | `texaco`   | Tanker   |
   | `shell`    | Tanker   |
   | `arco`     | Tanker   |
   | `overlord` | AWACS    |
   | `magic`    | AWACS    |
   | `darkstar` | AWACS    |

2. **Role tokens** — generic role words (last-word match for multi-word tokens):

   | Token(s)                  | Class   |
   |---------------------------|---------|
   | `tower`, `approach`, `departure`, `radar` | ATC |
   | `marshal`, `paddles`, `lso`               | Carrier |
   | `awacs`, `gci`                             | AWACS  |
   | `wingman`, `lead`, `two`, `three`, `four` | Flight |
   | `rio`, `wso`, `jester`                    | Crew   |
   | `jtac`, `fac`                             | JTAC   |

3. **Class keywords** — literal class names (`atc`, `carrier`, `awacs`,
   `tanker`, `flight`, `crew`, `jtac`, `ground`).

When resolution returns `None`, the session falls back to the Agent Service.
Multi-word tokens like `"nellis tower"` are resolved via the last word (`"tower"` → ATC).

## Cue Words

Cue words are single-word engagement markers included in the universal grammar.
They appear in structured commands before the action/target, following the
pattern `[cue] [action] [target] [appendices]`.

Defined in [`crates/kiki-speech/src/grammar.rs`](../../crates/kiki-speech/src/grammar.rs):

| Cue Word  | Typical Use                              |
|-----------|------------------------------------------|
| `attack`  | Attack a target: "Two, attack the bridge"|
| `engage`  | Engage a threat: "Two, engage air defenses" |
| `strike`  | Strike a target: "Flight, strike the SAM site" |
| `kill`    | Kill order: "Two, kill the MiG"          |
| `fire`    | Weapons release: "Two, fire at will"     |

Slot introducers (`from`, `with`, `at`, `bearing`, `heading`) and number words
(`one`–`twelve`) are also included to capture appendices like
`"from the north with mavericks"` or `"bearing two seven zero"`.

## Configuration

No new configuration keys are required for the initial implementation. The
universal grammar mode is activated per-PTT-press via `on_ptt_start_universal()`.

Future `CommandParserConfig` options (post-MVP):

| Key                                       | Default | Description                                    |
|-------------------------------------------|---------|------------------------------------------------|
| `speech.universal-mode`                   | `false` | Enable universal PTT mode globally             |
| `speech.recipient-resolver.extra-tokens`  | `[]`    | User-defined callsign-to-class mappings        |
| `speech.command-parser.min-body-words`    | `1`     | Minimum words in body before accepting a parse |
| `speech.command-parser.cue-words`         | (built-in) | Override the built-in cue word list        |

## Limitations

1. **Vosk grammar constraint** — The universal grammar is a flat list of
   allowed phrases. Vosk will only recognise words in this list, so novel
   callsigns or recipient names not in the built-in tables will not be
   recognised. Workaround: add them via `extra-tokens` config.

2. **No comma in Vosk output** — Vosk does not emit punctuation. The comma
   boundary between recipient and body must be inferred from word position
   alone (first 1–2 words → recipient, remainder → body). This can misparse
   short commands where the first word is also a catalog phrase.

3. **Greedy stem matching** — The command parser removes words from the end
   of the body until a catalog phrase matches. This means ambiguous suffixes
   (e.g., "request fuel state" where both "request fuel" and "request fuel
   state" are valid phrases) always resolve to the longest match. If the
   longer phrase does not exist in the catalog, it falls back to the shorter.

4. **Cross-class phrase collision** — The universal grammar contains phrases
   from all classes. If two classes share a phrase (currently `"checking in"`
   and `"request launch"` per catalog validation), the `RecipientResolver`
   result determines which class is used, which may not match pilot intent.

5. **No sender parsing** — The optional `[sender]` field in the NATO format is
   not parsed. If the pilot says their own callsign before the command body
   it may be absorbed into the recipient token or body incorrectly.

## Relation to Existing Design

This feature extends the recognizer design documented in [../../crates/kiki-speech/vosk-intent-recognizer.md](../../crates/kiki-speech/vosk-intent-recognizer.md).
The two-stage grammar swap (described there) continues to work in both targeted and
universal modes: after `DispatchedStructured` identifies the intent, the orchestrator
may initiate a parameter grammar swap if the resolved intent has a `parameter_grammar`.

The `RecipientClass` enum and `RecognitionOutcome` types are defined in
[`crates/kiki-core/src/speech/mod.rs`](../../crates/kiki-speech/src/lib.rs).
The `IntentCatalog` is defined in
[`crates/kiki-core/src/intents/catalog.rs`](../../crates/kiki-core/src/intents/catalog.rs).

## Open Questions

1. **Boundary detection robustness** — Vosk may elide the comma separator. The
   parser should also match spoken boundary cues (`"go ahead"`, `"this is"`,
   `"over"`) and a configurable silence gap as a separator fallback.
2. **Ambiguous recipients** — Some callsigns (e.g., "Two") are both wingman
   numbers and ATC positions. Resolution priority should be: DCS context
   (known active ATC list) > phonetic number in `RecipientClass::Flight`.
3. **Cross-class phrase collision** — The universal grammar includes phrases
   from all classes. If two classes share a phrase (currently only
   `"checking in"` and `"request launch"` per catalog validation), the
   `RecipientResolver` result determines the correct class, avoiding collision.
