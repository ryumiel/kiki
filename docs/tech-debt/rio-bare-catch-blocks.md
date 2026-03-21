# Rio Bare Catch Blocks

## Status

Resolved

## Affected Modules

- `rio/src/core/state-client.ts`
- `rio/src/transport/audio-ws.ts`
- `rio/src/transport/ws.ts`
- `rio/src/agent/jester.ts`

## Impact

5 bare `catch {}` blocks silently discard exceptions without logging the error
object. When JSON parsing or file reads fail, the error message and stack trace
are lost, making root-cause diagnosis harder (e.g., truncated SSE frames,
malformed WebSocket payloads, corrupt commands.json).

## Why It Exists

Pre-existing pattern from before structured logging was adopted. The Wave 3
logging migration replaced the log calls inside these catch blocks but kept
the bare catch syntax to limit scope.

## Suggested Cleanup Direction

Capture the error variable and log it with pino's error serializer:

```typescript
// Before
} catch {
  log.error("Failed to parse SSE data");
}

// After
} catch (err) {
  log.error({ err }, "Failed to parse SSE data");
}
```

All 5 sites follow the same pattern — straightforward mechanical fix.

## Cleanup Trigger

Next time any of the affected files are modified for a functional change.

## Priority

Low

## Resolution

All 5 bare `catch {}` blocks now capture the error variable and pass it to
pino's error serializer as `{ err }`:

- `rio/src/core/state-client.ts` (2 sites): SSE parse + /v1/state parse
- `rio/src/agent/jester.ts` (1 site): commands.json load
- `rio/src/transport/audio-ws.ts` (1 site): audio-ws message parse
- `rio/src/transport/ws.ts` (1 site): incoming message parse

## Related Docs

- [ADR-010: Workspace Logging Convention](../adr/adr-010-workspace-logging-convention.md)
