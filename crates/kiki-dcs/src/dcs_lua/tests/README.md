# DCS Lua Adapter Tests

## How To Run

```bash
cargo test -p kiki-dcs dcs_lua
```

## Where Tests Live

There is no standalone `tests/` target for the DCS Lua adapter. Coverage lives
next to the implementation in:

- `client.rs`
- `commands.rs`
- `protocol.rs`

This README is the module-local test entry point only.

## Coverage Highlights

- JSON protocol parsing and event/response discrimination
- command-builder helpers for DCS Lua commands
- disconnected-client behavior and request/response error handling

These unit tests do not require a live DCS instance. Live bridge validation is
handled separately through runtime or harness workflows.
