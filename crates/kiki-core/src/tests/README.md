# Core Tests

## How To Run

```bash
cargo test -p kiki-core
```

Targeted examples:

```bash
cargo test -p kiki-core intents::catalog
cargo test -p kiki-core context_v2
cargo test -p kiki-core checklists
```

## Fixtures and env vars

The [catalog tests](../intents/catalog.rs) read the repository's
[intent definitions](../../../../contracts/intents/). Leave
`INTENT_DEFINITIONS_DIR` unset for default discovery checks. When it is set,
`test_load_default_resolves_from_nested_working_directory` returns early
without exercising the nested-directory lookup.

## Where Tests Live

`kiki-core` does not keep a separate integration harness under `src/tests/`.
Most coverage lives beside the modules it exercises (`context_v2.rs`,
`intents/catalog.rs`, `rules.rs`, `checklists/mod.rs`, and related files).
This README is only the entry point for that coverage.

## Coverage Highlights

- intent catalog loading, routing enums, phrase resolution, and completeness
  validation
- context and phase heuristics in `context.rs` and `context_v2.rs`
- checklist runtime behavior and rule-engine cooldown logic
- config, dotenv, path, mission, logging, overlay, transcript, and
  session-log helpers
