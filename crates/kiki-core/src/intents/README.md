# Intents Module

## Purpose

Runtime intent catalog and definition management. The `IntentCatalog` is the sole source of intent data at runtime, loading all communication intent definitions from JSON files in the `contracts/intents/` directory tree (with subdirectories `common/` and `f-14/`). This module provides lookup APIs for grammar phrases, intent resolution, and per-class intent enumeration.

## Public API / Entry Points

**`IntentCatalog`** — Immutable runtime index of all communication intents:

- `load_default()` — Loads all `.json` files from the `contracts/intents/` directory tree (or `INTENT_DEFINITIONS_DIR` env var override). Returns an error if fewer than 8 active files are found.
- `load(dir)` — Loads all `.json` files from a specified directory (skipping those starting with `_`).
- `find_by_id(id)` — Searches all intents for a matching intent ID (e.g., `"COMMS.ATC_INBOUND"`).
- `find_by_text(text)` — Searches all intents for a match against `triggers` field (if present) or `phrases` field (fallback).
- `get_all()` — Returns all intents across all recipient classes.
- `get_by_category(category)` — Returns all intents matching a specific typed `RoutingCategory` enum value (not a case-insensitive string lookup).
- `get_grammar_phrases(class)` — Returns all trigger phrases for a specific recipient class.
- `resolve_phrase(class, phrase)` — Maps a recognized phrase to a canonical intent ID for a specific recipient class.
- `intents_for_class(class)` — Enumerates all available intents for a recipient class.

## Intent Definition Files

Intents are defined in JSON files within the `contracts/intents/` directory tree. The module loads the 8 active intent-definition files from subdirectories:

- `atc.json` — Air Traffic Control intents
- `carrier.json` — Carrier operations intents
- `awacs.json` — AWACS (Airborne Warning and Control System) intents
- `tanker.json` — Tanker (aerial refueling) intents
- `flight.json` — Flight lead / wingman intents
- `groundcrew.json` — Ground crew intents
- `jester.json` — F-14 Jester intents
- `jtac.json` — JTAC (Joint Terminal Attack Controller) intents

Files starting with `_` (e.g., `_example.json`) are skipped during loading.

## File Format

Each JSON file must conform to the authoritative schema:

- [Intent Definition Schema](../../../../contracts/intent-definition.schema.json)

Do not restate schema fields here; refer to the contract for field definitions and validation rules.

## Environment Variables

- `INTENT_DEFINITIONS_DIR` — Override the default `contracts/intents/` directory path. If not set, defaults to `contracts/intents/` relative to the repository root.

## VAICOM Integration

The legacy `COMM_INTENTS` static array has been deleted. The `CommIntentCategory` enum has been deleted and replaced with the typed `RoutingCategory` enum used by `catalog.rs`. The `IntentCatalog` is the authoritative runtime source for all intent data, and routing/validation is performed using the typed `RoutingCategory` for each intent.

## RoutingCategory

`RoutingCategory` is the runtime routing surface for comm intents. It determines
which recipients can execute an intent, how the runtime validates radio versus
ICS context, and which VAICOM recipient category string is used when the intent
is dispatched to DCS.

| RoutingCategory | VAICOM recipient category | Notes |
|-----------------|---------------------------|-------|
| `Tanker` | `Tanker` | direct mapping |
| `Awacs` | `AWACS` | direct mapping |
| `Atc` | `ATC` | shared wire category with carrier controllers |
| `Carrier` | `ATC` | distinguished from shore ATC during validation |
| `Wingman` | `Flight` | flight and wingman execution surface |
| `Ground` | `Crew` | ground crew and related support intents |
| `Jester` | `Jester` | ICS-only path |
| `Jtac` | `JTAC` | direct mapping |

Important boundary:

- `RoutingCategory` is not the same thing as `RecipientClass`.
- `RoutingCategory` owns execution and validation intent.
- `RecipientClass` owns speech-grammar grouping.

Carrier and ATC intentionally share the VAICOM `ATC` recipient category on the
wire. The runtime disambiguates them with recipient metadata and current radio
context rather than with a separate transport string.

## Quickstart

From the workspace root, run `cargo test -p kiki-core intents::catalog`.
See [Core test fixtures](../tests/README.md#fixtures-and-env-vars) for the
default discovery environment.

## Completeness Validation

The module includes tests to ensure the `IntentCatalog` meets completeness requirements:

- All active non-underscore JSON files in the default directory load successfully
- At least 225 intents are loaded (the current completeness floor enforced by tests)
- All intents have required fields: `id`, `description`, `phrases`, `routing_category`
- All intent IDs are unique and match the pattern `COMMS.[A-Z0-9_]+`
- All routing categories are valid lowercase values: `tanker`, `awacs`, `atc`, `carrier`, `wingman`, `ground`, `jester`, `jtac`
- No duplicate phrases within a recipient class
- Loaded recipient classes and routing categories parse to the typed enums used by the runtime and VAICOM adapter

## Related

- **Schema**: [contracts/intent-definition.schema.json](../../../../contracts/intent-definition.schema.json)
- **Speech Module**: [kiki-speech](../../../kiki-speech/README.md) (primary consumer)
- **VAICOM Adapter**: [kiki-dcs/src/vaicom/README.md](../../../kiki-dcs/src/vaicom/README.md)
- **Intent Definitions**: `contracts/intents/` (JSON source files)
