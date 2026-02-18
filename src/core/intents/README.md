# Intents Module

## Purpose

Runtime intent catalog and definition management. This module is responsible for loading, indexing, and serving communication intent definitions used by the speech recognition engine and command dispatchers.

## Public API / Entry Points

**`IntentCatalog`** — Immutable runtime index of all communication intents:
- `load(dir)` — Loads all `.json` files from the specified directory (skipping those starting with `_`).
- `get_grammar_phrases(class)` — Returns all trigger phrases for a specific recipient class.
- `resolve_phrase(class, phrase)` — Maps a recognized phrase to a canonical intent ID.
- `intents_for_class(class)` — Enumerates all available intents for a recipient.

## File Format

Intents are defined in JSON files within the `intent_definitions/` directory. Each file corresponds to a `RecipientClass`.

The format is governed by the authoritative schema:
- [Intent Definition Schema](../../../contracts/intent-definition.schema.json)

## Sync Validation

The module includes tests to ensure the `IntentCatalog` remains synchronized with the legacy `COMM_INTENTS` constants. This guarantees backward compatibility and consistent behavior across the transition to dynamic intent loading.

## Related

- **Schema**: [contracts/intent-definition.schema.json](../../../contracts/intent-definition.schema.json)
- **Speech Module**: [core/speech](../speech/README.md) (primary consumer)
- **Intent Definitions**: `intent_definitions/` (JSON source)
