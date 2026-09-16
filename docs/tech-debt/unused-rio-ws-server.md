# Unused Rio WS Server on Port 7210

## Affected Modules

- `rio/src/transport/ws.ts` (`startRioServer()` implementation)
- `rio/src/index.ts` (server startup)
- `crates/kiki-core/src/config_registry.rs` (`rio.ws-port` config key)
- `rio/src/coordinator/message-handler.ts` (no importer and no test)
- `rio/src/coordinator/jester.ts` and `rio/src/coordinator/jester-handler.ts` (import only each
  other; unit-tested)
- `rio/src/coordinator/slot-resolver.ts` (test-only)

## Impact

The Rio WS server on port 7210 is started on every Rio launch but has zero
production callers. This adds a listening port that nothing connects to, an
unused config key (`rio.ws-port` / `RIO_WS_PORT`), unit tests that exercise
dead code, and developer confusion about which ports are actually part of the
Core-Rio communication path.

The neighbouring coordinator modules `intent.ts`, `templates.ts`, `slots.ts`, `grading.ts`, and
`rio/src/data/intent-definitions.ts` are not dead code: `rio/tests/sim/transcript.ts` exercises
them through `npm run simulate:transcripts` in CI.

## Why It Exists

The server was built as a generic integration point for external clients to
connect to Rio and send transcripts or receive tool requests. The actual
Core-Rio communication evolved to use a different topology: Rio connects
outbound to Core's :7200 as a WebSocket client (`RioCoordinator.connectToCore()`),
and Desktop streams PTT audio to Rio's :8080 audio server. No external
integration ever materialized to use the :7210 endpoint.

## Suggested Cleanup Direction

- Remove `startRioServer()` from `rio/src/transport/ws.ts` and its call site
  in `rio/src/index.ts`.
- Remove `rio.ws-port` config key from `crates/kiki-core/src/config_registry.rs`
  and its `dot_key_to_env_var` mapping.
- Remove or relocate unit tests in `rio/src/transport/ws.test.ts` that only
  exercise the server (keep any tests that cover shared message-parsing logic).
- Update `rio/README.md` and `docs/arch/overview.md` where they name :7210, and remove
  the legacy listener authentication section from [Core-Rio IPC](../ipc/core-rio.md).
- Update the desktop settings UI if it displays `rio.ws-port` to the user.

## Cleanup Trigger

When working on the Core-Rio IPC (e.g., the audio/control WebSocket split),
since that work already touches the port layout and documentation.

## Priority

Low

## Related Docs

- [Implementation follow-up](https://github.com/ryumiel/kiki/issues/268)

- [Core-Rio IPC](../ipc/core-rio.md)
- [Rio boundary](../arch/rio-boundary.md)
- [ADR-013: Dedicated Audio WebSocket](../adr/adr-013-dedicated-audio-websocket.md)
