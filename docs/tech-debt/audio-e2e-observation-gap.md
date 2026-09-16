# Audio E2E Observation Gap

## Affected Modules

- `rio/tests/e2e/`
- `rio/src/transport/audio-ws.ts`

## Impact

The audio-pipeline suite cannot establish production audio correctness: its client uses an
obsolete payload and lacks the required authentication token, and its process-local spy cannot observe
provider traffic from the external Rio server. Its async skip helper also needs verification.

## Why It Exists

The test constructs its own message format and observes a different process from the server
under test. Neither arrangement enforces compatibility with the production audio boundary.

## Suggested Cleanup Direction

Exercise the production audio handler with authenticated, protocol-valid input and a controlled
provider boundary. Make readiness asynchronous where needed and verify both skip and run paths.
Keep deterministic coverage independent of live credentials.

## Cleanup Trigger

Before treating the audio-pipeline suite as production validation or extending its coverage.

## Priority

Medium

## Related Docs

- [Implementation follow-up #266](https://github.com/ryumiel/kiki/issues/266)
- [E2E guide](../../rio/tests/e2e/README.md)
- [Desktop-Rio audio IPC](../ipc/desktop-rio-audio.md)
