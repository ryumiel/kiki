# Speech Grammar Addressing Policy — Implementation Notes

Archived migration note retained after the `routing_category`, `GroundCrew`,
and `Jester` changes landed in code and active speech module docs.

This document complements the policy in `speech-grammar-addressing-policy.md`.
It captures codebase-alignment details, migration steps, and known mismatches
between the current repository state and the desired policy.

## Current repo mismatches (as of 2026-02-24)

### 1) `ground` is not currently an ATC role token

- In `intent_definitions/_recipient_map.json`, `role_tokens` includes "tower",
  "approach", "departure", etc., but not "ground".
- "ground" currently appears only in `class_keywords` mapped to `Ground`.

Policy requirement:

- "ground" must be a **speakable ATC role token**.

Implication:

- Add `"ground": "ATC"` to `role_tokens`.
- Remove `"ground"` from `class_keywords`, or ensure class keywords are never
  included in speakable recipient-token sets.

### 2) `_grammar_tokens.json` mixes class keywords into `recipient_names`

- `recipient_names` currently contains: `awacs`, `tanker`, `tower`, `carrier`,
  `flight`, `crew`, `jtac`, `ground`.

Policy requirement:

- Only **speakable address tokens** should appear in grammar token lists.
- Class keywords must not be speakable.

Implication:

- Replace `recipient_names` with a more precise structure, e.g.:
  - `recipient_role_tokens`
  - `recipient_callsign_tokens`
  - `recipient_nickname_tokens`
  - keep `class_keywords` separate and non-speakable

### 3) `rio`/`jester` currently map to `Crew`

- `_recipient_map.json` has `"rio": "Crew"` and `"jester": "Crew"`.

Policy requirement:

- Address cockpit AI as **Jester** only; do not include "rio" as a callable
  prefix by default.

Migration options:

- MVP: remove `"rio"` from speakable recipient token sets; keep or remove from
  resolver mapping depending on whether backward-compat transcripts matter.
- If you want backward compatibility, treat `"rio"` as an alias for `Jester`
  in parsing but do not include it in grammar expansion (so it won't be
  intentionally recognized).

## RecipientClass changes (GroundCrew + Jester)

### Current state

- `RecipientClass` includes `Crew` and a separate `Ground` variant.
- `RecipientClass::from_category("Ground" | "Crew")` maps both to `Crew`.

Policy target

- Split `Crew` into:
  - `GroundCrew` (ground crew intents)
  - `Jester` (cockpit AI intents)

Decision: remove `RecipientClass::Ground` (Option A)

Rationale:

- `Ground` is currently documented as “future use”.
- VAICOM categories already treat “Ground” as a sub-type of crew, and the speech
  policy makes `GroundCrew` the canonical class.

Implications:

- Replace the `Ground` enum variant with `GroundCrew`.
- Update `RecipientClass::from_category("Ground")` to map to `GroundCrew`.
- Update `_recipient_map.json` so `"ground"` is not a class keyword; it becomes
  an ATC role token (see §1).

## `category` → `routing_category` migration

### Current state

- The JSON schema defines `category` inside `intents[*]` only.
- Many intent definition files repeat the same `category` for every intent.
- Core code uses `intent.category` for dispatch/validation.

Policy target

- Rename `category` → `routing_category`.
- Allow a file-level default `routing_category` with per-intent override.

Recommended migration plan

1. Schema: accept both `category` and `routing_category` temporarily.
2. Loader: map `routing_category` with precedence:
   - `intent.routing_category ?? intent.category ?? file.routing_category ?? file.category ?? null`
3. Emit warnings when legacy `category` is used.
4. Update JSON files to `routing_category`.
5. Remove legacy `category` support after one deprecation cycle.

### Target `routing_category` values

The intent-definition schema currently constrains `category` to:

- `tanker`, `awacs`, `atc`, `carrier`, `wingman`, `ground`, `jtac`

After the split (`Crew` → `GroundCrew` + `Jester`) and the rename
(`category` → `routing_category`), the recommended target enum set is:

- `tanker` — Tanker routing/dispatch
- `awacs` — AWACS routing/dispatch
- `atc` — ATC routing/dispatch
- `carrier` — Carrier routing/dispatch
- `wingman` — Flight/wingman routing/dispatch
- `ground` — GroundCrew routing + validation (ICS-only, WoW-gated)
- `jtac` — JTAC routing/dispatch
- `jester` — Jester routing + validation (ICS-only, not WoW-gated)

Notes:

- `routing_category` should remain optional. If omitted, no special routing or
  validation rules apply beyond recipient-class selection.
- `ground` remains valid and is the canonical routing category for GroundCrew.

## Context handling: Radio vs ICS

### Current state

- `radio_session.rs` builds ambiguity rules from `recipients_on_frequency`.

Policy target

- Apply the same ambiguity logic for ICS sessions:
  - if only one eligible ICS recipient, allow `message`
  - if multiple eligible recipients, require `recipient+message`

Implication

- Define a reliable way to compute “eligible ICS recipients” at session start.
  Example gating rules:
  - Jester: eligible when ICS PTT slot is active
  - GroundCrew: eligible when WoW true (and any other needed constraints)

## Carrier + JTAC follow-up

The policy doc includes stubs for Carrier and JTAC. A future design phase should
cover:

- Carrier phase-driven addressing (marshal vs paddles/LSO, recipient forbidden
  on certain phases)
- Dynamic nickname vocabularies (ballcall, armaments, carriers, notable ATCs)
- JTAC structured exchanges and slot grammars
