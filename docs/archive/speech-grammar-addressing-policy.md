# Speech Grammar Addressing Policy (Vosk)

Archived proposal retained after recipient-addressing rules became part of the
active speech module documentation in
[../../crates/kiki-speech/architecture.md](../../crates/kiki-speech/architecture.md).

## Summary

This document proposes a data-driven way to control **how users address recipients** in Vosk grammars (radio + ICS), without relying on recipient class names being speakable.

Key outcomes:

- `recipient_class` names (e.g. "GroundCrew", "Flight") are **not speakable** as `<recipient>` prefixes.
- **GroundCrew** is **ground crew only** and is addressed by **nicknames** (e.g. "chief", "sarge"), with **mandatory recipient prefix**.
- A new recipient class **Jester** is introduced for cockpit AI; in ICS, its prefix is **optional only when unambiguous**.
- **ATC** uses role-addressing ("tower", "ground", "approach", "departure"), with **per-intent allowed roles**.
- The intent definition field `category` is renamed to **`routing_category`** to reflect its real meaning (routing/validation), and can be lifted to a file-level default with per-intent overrides.

Note: `recipient_class` values should be PascalCase (e.g. "ATC", "Carrier", "GroundCrew").

This is a design/contract discussion document. It intentionally avoids implementation details beyond describing required behavior.

## Constraints and context

- Vosk recognition is **grammar-constrained**; out-of-vocabulary words degrade recognition. The repository includes a validator `scripts/validate-vosk-grammar.mjs` that enforces vocabulary alignment.
- The current radio session grammar generator composes three shapes:
  - `<message>`
  - `<recipient> <message>`
  - `<recipient> <sender> <message>`

To support the rules below, we need an explicit **addressing policy** that can enable/disable these shapes per context and recipient class.

## Contexts: Radio vs ICS

This policy applies to two recognition contexts:

- **Radio**: the active tuned radio / recipients on frequency.
- **ICS**: intercom-only recipients (e.g. Jester, GroundCrew).

The addressing policy must be selected with the recognition context in mind.
In particular, the `optional_when_unambiguous` behavior depends on knowing the
current context and the set of eligible recipients.

## Goals

- Represent recipient addressing rules explicitly (by class default + per-intent override).
- Avoid accidental or invalid utterance shapes (e.g. forbidding player callsign insertion for GroundCrew).
- Support ATC role constraints per intent ("Ground" for taxi vs "Tower" for takeoff, etc.).
- Support Jester as its own class, with optional prefix only when no other ICS recipient competes.
- Keep the system compatible with existing routing/validation behavior, but make it clearer by renaming `category` → `routing_category`.

## Non-goals

- This document does not specify new UI/UX.
- This document does not redesign VAICOM/DCS integration.
- This document does not define a full carrier-specific phase model; it only defines the addressing mechanism needed to express such rules.

## Carrier: BALL_CALL nicknames (note)

Ballcall nicknames (and, more broadly, other nickname vocabularies such as
armaments (e.g. "paveway"), carriers (e.g. "roosevelt" for CVN-71), and notable
ATCs) should be sourced from **per-aircraft and per-theater data**, not encoded
in this addressing-policy doc.

This design phase only records the addressing mechanism needed to *support*
such dynamic vocabularies later.

### Current scope (F-14 only)

Since the project currently targets the F-14 Tomcat, it is sufficient for
`COMMS.BALL_CALL` to support only:

- "tomcat ball"

## Vocabulary model: speakable vs non-speakable tokens

Today, some class-ish words are treated as speakable recipient prefixes (e.g. "flight"). This conflicts with the requirement that `recipient_class` must not be speakable as `<recipient>`.

### Proposed split

Maintain two distinct sets:

1. **Recipient address tokens (speakable)**
   - Callsigns (e.g. "texaco", "overlord")
   - Role tokens (e.g. "tower", "marshal")
   - Nicknames/aliases (e.g. "chief", "sarge", "jester")

2. **Recipient class keywords (non-speakable)**
   - Words that exist only for classification hints or filtering (e.g. "crew", "flight", "tanker", "awacs", "atc", "carrier")
   - These must never be included in `<recipient>` parsing or `<recipient> ...` grammar expansion.

This ensures:

- Invalid: "crew request ground power" (class keyword not speakable)
- Valid: "chief request ground power" (nickname is speakable)

## Addressing policy

### Terminology

- **Recipient prefix**: a speakable token identifying who you’re addressing.
- **Sender prefix**: the player identifier (callsign or modex), when used.
- **Template**: one of the allowed utterance shapes.

### Templates

Define a small set of templates:

- `message`
  - Example: "request bogey dope"
- `recipient+message`
  - Example: "tower request takeoff"
- `recipient+sender+message`
  - Example: "texaco one one viper one one approaching for refuel"

A per-class/per-intent policy must be able to enable/disable templates.

### `optional_when_unambiguous` (algorithm)

When a class policy says the recipient prefix is `optional_when_unambiguous`,
apply this rule at session start:

- Compute the set of **eligible recipients** for the current context.
  - **Radio**: recipients on the tuned frequency.
  - **ICS**: recipients eligible on ICS (e.g. Jester always; GroundCrew only
    when its gating conditions are true).
- If `eligible_recipients.len() == 1`, allow `message` and `recipient+message`.
- Otherwise, require explicit recipient prefix (only `recipient+message`).

This mirrors the existing radio ambiguity concept ("require explicit recipient
when multiple recipients exist"), but generalizes it to ICS.

### GroundCrew (ground crew) policy

Requirements:

- GroundCrew is ground crew only.
- Recipient prefix is **mandatory**.
- Allowed recipient tokens are nicknames such as "chief" and "sarge".
- Player callsign insertion is **forbidden**.

Policy:

- Allowed templates: `recipient+message` only
- Recipient prefix: `required`
- Sender prefix: `forbidden`

Examples:

- Valid: "chief request to turn on ground power"
- Invalid: "request to turn on ground power" (missing recipient)
- Invalid: "chief viper one one request to turn on ground power" (sender forbidden)
- Invalid: "crew request to turn on ground power" (class keyword not speakable)

### Jester (cockpit AI) policy

Jester is a distinct recipient class from GroundCrew.

Requirements:

- Jester is an ICS context recipient.
- Prefix is optional **only when unambiguous** (no other eligible ICS recipients).
- Sender prefix remains forbidden (no player callsign insertion on ICS).

Policy:

- Allowed templates:
  - Always: `recipient+message`
  - Additionally allow `message` **only when** Jester is the only eligible/active ICS recipient
- Recipient prefix: `optional_when_unambiguous`
- Sender prefix: `forbidden`

Examples:

- If only Jester is eligible on ICS:
  - Valid: "set radar to range twenty"
  - Valid: "jester set radar to range twenty"
- If Jester + GroundCrew are eligible on ICS:
  - Invalid: "set radar to range twenty" (must disambiguate)
  - Valid: "jester set radar to range twenty"
  - Valid: "chief request ground power"

### Flight / Tanker / AWACS policy (callsign addressing)

Requirements:

- These classes may use explicit recipient callsigns.
- These classes may allow player callsign insertion (common radio etiquette).

Policy (typical):

- Allowed templates: `message`, `recipient+message`, `recipient+sender+message`
- Recipient prefix: `optional_when_unambiguous` (or always optional, depending on radio context)
- Sender prefix: `allowed`

Example:

- Valid: "texaco one one viper one one approaching for refuel"

### ATC policy (role addressing + per-intent role constraints)

Requirements:

- ATC recipients are spoken as roles: "tower", "ground", "approach", "departure".
- Allowed roles are constrained per intent.
- No crossover: "ground" here is strictly an ATC role token, not a GroundCrew nickname.
- Recipient prefix is **mandatory** (radio realism).
- Sender prefix is **mandatory** (radio realism).

Policy:

- Allowed templates: `recipient+sender+message`

Assumption: the player callsign is always configured/available (fixed preset).

If the player callsign is not configured at runtime, ATC voice commands should
be treated as unavailable and the system should surface a clear configuration
error (rather than silently generating an incomplete grammar).

Recipient tokens are restricted per intent via `allowed_recipient_roles`.

Important: `ground` must be treated as an **ATC role token** (speakable
recipient prefix), not a class keyword.

Examples:

- Taxi intent:
  - Valid: "ground enfield one one request taxi"
  - Invalid: "tower request taxi" (role not allowed)

### Carrier policy (stub)

Carrier addressing frequently uses role-style recipients (e.g. "marshal",
"paddles", "lso") and can be phase-dependent. This policy phase is out of scope
for this document, but Carrier should follow the same framework:

- Recipient prefix likely `required` for most carrier radio calls.
- Sender prefix may be `required` (similar to ATC) depending on realism goals.
- Some intents may explicitly forbid `<recipient>` (phase-driven exceptions).

Carrier details should be covered in a dedicated carrier comms design phase.

### JTAC policy (stub)

JTAC uses role tokens (e.g. "jtac", "fac") and often follows a structured
exchange pattern. This document does not define JTAC phrase structure, but JTAC
should be explicitly assigned a policy (either aligning with ATC-style strict
prefixes or Flight-style optionality).

JTAC details should be covered in a dedicated JTAC design phase.

## `routing_category` (rename from `category`)

The current `category` field behaves as a routing/validation hint (e.g. "ground" implies special validation). To make this explicit, rename `category` → `routing_category`.

**Status (Phase 4):** The typed `RoutingCategory` enum has been implemented in `src/core/intents/catalog.rs`. Intent entries now use `Option<RoutingCategory>` instead of stringly-typed fields. The migration from legacy `CommIntentCategory` is complete.

### File-level default with per-intent override

To reduce duplication, allow intent definition files to specify:

- `routing_category` at the file root as a **default** for all intents in that file.
- Optionally allow per-intent `routing_category` to override the default.

Resolution order:

- `intent.routing_category ?? file.routing_category ?? null`

Guidance:

- If you want to avoid per-intent overrides entirely, split definitions into multiple files per `recipient_class` (e.g. `GroundCrew.ground.json` vs `GroundCrew.other.json`).

## Contract / schema changes (high-level)

This document is contract-first; exact field names can be finalized later, but the contract must represent:

1. Add new `recipient_class`: `Jester`
2. Rename `recipient_class` value `Crew` → `GroundCrew` (ground crew only)
3. Rename `category` → `routing_category`, and optionally support file-level default
4. Addressing policy controls:
   - Allowed templates (`message`, `recipient+message`, `recipient+sender+message`)
   - Recipient prefix requirement mode (`required`, `optional_when_unambiguous`, `forbidden`)
   - Sender prefix allowed/forbidden
5. Token constraints:
   - Class keywords are non-speakable
   - Per-class/per-intent allowed recipient address tokens (nicknames/roles/callsigns)
   - For ATC: per-intent allowed role set

## Data sources to update (conceptual)

- Recipient token map (currently `_recipient_map.json`):
  - Add: "chief"/"sarge" → `GroundCrew`
  - Add: "jester" → `Jester`
  - Remove or disable "rio" as a callable recipient prefix (policy: address cockpit AI as "jester").
  - Ensure `ground` is an ATC role token (speakable) and is not treated as a class keyword.
  - Ensure class keywords ("crew", "flight", etc.) are not treated as speakable `<recipient>` tokens.

- Grammar tokens (currently `_grammar_tokens.json`):
  - The current `recipient_names` list mixes class keywords ("flight", "crew")
    with role tokens ("tower"). This should be split or redefined so only
    speakable address tokens appear in the grammar.

- Intent definition files:
  - `intent_definitions/groundcrew.json` (or equivalent): ground crew intents only
  - `intent_definitions/jester.json`: cockpit AI intents
  - `intent_definitions/atc.json`: add per-intent allowed ATC roles

## Open questions

- (Removed) We do not include "rio" as a callable nickname/synonym; the cockpit AI recipient is addressed as "jester".
