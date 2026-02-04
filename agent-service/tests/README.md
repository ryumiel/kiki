# Agent Service Testing

## How to Run
Tests are powered by [Vitest](https://vitest.dev/).

```bash
# Run all tests
npm test

# Run in watch mode
npm run test:watch
```

## Contract Validation
The Agent Service strictly enforces IPC contracts defined in the [shared/contracts](../../shared/contracts) directory.

```bash
# Validate local implementation against JSON schemas
npm run validate:contracts
```

## Coverage Notes
- **Intent Recognition**: Extensive unit tests for mapping transcripts to `COMMS.*` and `CHK.*` intents.
- **IPC Transport**: Integration tests for `AgentCoordinator` connection logic and message framing.
- **Validation**: Ensures that all generated `tool_request` payloads conform to the authoritative schemas.

## Environment Variables
The following variables may be required for certain integration tests (mocked by default):
- `XAI_API_KEY`: Required if running live xAI integration tests.
