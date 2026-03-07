# Intents Module

## Purpose

Runtime intent catalog and definition management. The `IntentCatalog` is the sole source of intent data at runtime, loading all communication intent definitions from JSON files in the `intent_definitions/` directory. This module provides lookup APIs for grammar phrases, intent resolution, and per-class intent enumeration.

## Public API / Entry Points

**`IntentCatalog`** — Immutable runtime index of all communication intents:

- `load_default()` — Loads all `.json` files from the `intent_definitions/` directory (or `INTENT_DEFINITIONS_DIR` env var override). Returns an error if fewer than 7 files are found.
- `load(dir)` — Loads all `.json` files from a specified directory (skipping those starting with `_`).
- `find_by_id(id)` — Searches all intents for a matching intent ID (e.g., `"COMMS.ATC_INBOUND"`).
- `find_by_text(text)` — Searches all intents for a match against `triggers` field (if present) or `phrases` field (fallback).
- `get_all()` — Returns all intents across all recipient classes.
- `get_by_category(category)` — Returns all intents matching a specific category (case-insensitive).
- `get_grammar_phrases(class)` — Returns all trigger phrases for a specific recipient class.
- `resolve_phrase(class, phrase)` — Maps a recognized phrase to a canonical intent ID for a specific recipient class.
- `intents_for_class(class)` — Enumerates all available intents for a recipient class.

## Intent Definition Files

Intents are defined in JSON files within the `intent_definitions/` directory. The module loads exactly 7 files:

- `atc.json` — Air Traffic Control intents
- `carrier.json` — Carrier operations intents
- `awacs.json` — AWACS (Airborne Warning and Control System) intents
- `tanker.json` — Tanker (aerial refueling) intents
- `flight.json` — Flight lead / wingman intents
- `crew.json` — Crew (ground) intents (provides both `Crew` and `Ground` dispatch categories)
- `jtac.json` — JTAC (Joint Terminal Attack Controller) intents

Files starting with `_` (e.g., `_example.json`) are skipped during loading.

## File Format

Each JSON file must conform to the authoritative schema:

- [Intent Definition Schema](../../../contracts/intent-definition.schema.json)

Do not restate schema fields here; refer to the contract for field definitions and validation rules.

## Environment Variables

- `INTENT_DEFINITIONS_DIR` — Override the default `intent_definitions/` directory path. If not set, defaults to `intent_definitions/` relative to the working directory.

## VAICOM Integration

The legacy `COMM_INTENTS` static array has been deleted. The `CommIntentCategory` enum has been deleted and replaced with a typed `RoutingCategory` enum (in `src/core/intents/catalog.rs`). The `IntentCatalog` is the authoritative runtime source for all intent data, and routing/validation is performed using the typed `RoutingCategory` for each intent.

## Completeness Validation

The module includes tests to ensure the `IntentCatalog` meets completeness requirements:

- All 7 JSON files load successfully
- At least 237 intents are loaded (baseline from legacy `COMM_INTENTS`)
- All intents have required fields: `id`, `description`, `phrases`, `category`
- All intent IDs are unique and match the pattern `COMMS.[A-Z0-9_]+`
- All categories are valid lowercase values: `tanker`, `awacs`, `atc`, `carrier`, `wingman`, `ground`, `jtac`
- No duplicate phrases within a recipient class
- Bidirectional sync with VAICOM intent mappings

## Related

- **Schema**: [contracts/intent-definition.schema.json](../../../contracts/intent-definition.schema.json)
- **Speech Module**: [kiki-speech](../../../kiki-speech/README.md) (primary consumer)
- **VAICOM Adapter**: [kiki-dcs/src/vaicom/README.md](../../../kiki-dcs/src/vaicom/README.md)
- **Intent Definitions**: `intent_definitions/` (JSON source files)
