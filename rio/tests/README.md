# Rio Testing

## How to Run
Tests are powered by [Vitest](https://vitest.dev/).

```bash
# Run all tests
npm test

# Run in watch mode
npm run test:watch
```

## Contract Validation
Rio strictly enforces IPC contracts defined in the [contracts](../../contracts) directory.

```bash
# Validate local implementation against JSON schemas
npm run validate:contracts
```

### Unified-state fixture

The cross-language state-client test and
[`validate:contracts`](../package.json#scripts) need
`contracts/fixtures/unified-state-full.json`. With the default local mode, the
[fixture helper](../scripts/prepare-unified-state-fixture.cjs) invokes the Rust
producer, so Cargo and the workspace's Rust prerequisites must be available. CI
downloads the current-run Rust artifact first and sets
`KIKI_UNIFIED_STATE_FIXTURE_MODE=artifact`; that mode requires a readable
fixture and never generates one. See the
[contract registry](../../contracts/README.md#generated-verification-artifacts)
for the artifact and retention policy.

## Coverage Notes
- **Intent Recognition**: Extensive unit tests for mapping transcripts to `COMMS.*` and `CHK.*` intents.
- **IPC Transport**: Integration tests for `RioCoordinator` connection logic and message framing.
- **Validation**: Ensures that all generated `tool_request` payloads conform to the authoritative schemas.

## Environment Variables
The following variables may be required for certain integration tests (mocked by default):
- `XAI_API_KEY`: Required if running live xAI integration tests.
