# End-to-End Testing Guide

This directory contains three complementary test modes for validating Rio's voice orchestration, intent recognition, and IPC integration with the Rust Core.

## Test Modes Overview

### Mode 1: IPC Chain Test (`ipc-chain.test.ts`)
**Purpose**: Validate Core ↔ Agent IPC transport and tool execution.

**When to use**: 
- Verify that `tool_request` payloads are correctly formatted and validated
- Test round-trip latency and response handling
- Ensure all 13 comm intents and 4 checklists execute without errors

**What it tests**:
- JSON schema validation against `contracts/tool-request.schema.json`
- IPC message framing and WebSocket transport
- Per-intent execution (parameterized test with `test.each()`)
- Response parsing and error handling

**Prerequisites**:
- Rust Core running on `ws://127.0.0.1:7200`
- DCS World active (for telemetry context)

**Run individually**:
```bash
npm test -- ipc-chain.test.ts
```

---

### Mode 2: xAI Intent Recognition Test (`xai-intent.test.ts`)
**Purpose**: Run an isolated xAI provider experiment using the historical catalog in
`utils/xai-test-client.ts`. This client supplies twelve COMMS intent strings plus checklist
and system tools. It does **not** use the production seven-intent `CONVERSATION_TOOLS`
catalog, shared Rio dispatch, or production provider lifecycle. Passing this experiment
is not evidence that the implemented Kiki conversation path works.

**When to use**:
- Verify that xAI correctly maps pilot utterances to the experiment’s local tool catalog functions
- Test positive cases (valid intents) and negative cases (out-of-scope utterances)
- Validate function call parameter extraction

**What it tests**:
- xAI Realtime API connectivity and session management
- Function call generation for the experiment’s twelve COMMS intent strings (Jester excluded)
- Negative test: xAI rejects non-tool utterances with text response
- Parameter extraction (`recipient`, `callsign`, `position`, `fuel_state`)

**Prerequisites**:
- `XAI_API_KEY` environment variable set
- Network access to xAI API
- Rust Core running (for context isolation)

**Known Limitations**:
- **Historical catalog**: The client and fixtures retain an independent, historical intent
  list, including identifiers absent from the canonical production catalog. Results describe
  that experiment only; they do not establish model training-data properties or production
  coverage. Use the offline conversation adapter tests and simulation harness for the shared
  production catalog. Live qualification of that path remains separate work.
- **Jester coverage**: Neither this experiment nor the production conversation catalog
  advertises Jester tools. IPC-only tests exercise a separate Core surface.

**Run individually**:
```bash
npm test -- xai-intent.test.ts
```

---

### Mode 3: Regression Harness (`regression.test.ts`)
**Purpose**: Validate end-to-end scenarios with multi-phase execution (xAI + IPC).

**When to use**:
- Test complete workflows: voice input → intent recognition → IPC execution
- Validate Jester intents (IPC-only, no xAI phase)
- Regression testing against YAML scenario definitions
- Measure latency and success rates across phases

**What it tests**:
- xAI intent recognition phase (skipped if `XAI_API_KEY` unavailable)
- IPC execution phase (requires Core running)
- Per-scenario result recording (success/skip/fail)
- Scenario filtering by mode (`modes: ["xai", "ipc"]`)

**Prerequisites**:
- Rust Core running on `ws://127.0.0.1:7200`
- DCS World active
- `XAI_API_KEY` optional (tests skip xAI phase if unavailable)

**Scenario Format (YAML)**:
```yaml
# tests/e2e/scenarios/example.yaml
- name: "Tanker refuel request"
  transcript: "Texaco, Sniper 3, request refuel"
  modes: ["xai", "ipc"]  # Run both phases
  expected_intent: "COMMS.TANKER_REQUEST_REFUEL"
  expected_function: "execute_comm"  # xAI function name
  slots:
    recipient: "Texaco"
    callsign: "Sniper 3"

- name: "Jester radar TWS"
  transcript: null  # No xAI phase for Jester
  modes: ["ipc"]    # IPC-only
  expected_intent: "JESTER.RADAR_TWS"
  expected_function: null  # No xAI function
  skip_reason: null
```

**Run individually**:
```bash
npm test -- regression.test.ts
```

---

## Running All Tests

```bash
# Run all three modes
npm test

# Run with watch mode
npm run test:watch

# Run specific mode
npm test -- ipc-chain.test.ts
npm test -- xai-intent.test.ts
npm test -- regression.test.ts
```

---

## Adding New Test Cases

### For Mode 1 (IPC Chain)
Edit `ipc-chain.test.ts` and add to the `intents` array:
```typescript
const intents = [
  "COMMS.TANKER_REQUEST_REFUEL",
  "COMMS.BALL_CALL",
  // Add new intent here
];
```

### For Mode 2 (xAI Intent)
Edit `xai-intent.test.ts` and add to the test cases:
```typescript
it("should recognize 'your new utterance'", async () => {
  const result = await client.sendTextAndWaitForFunctionCall(
    "your new utterance",
    30000
  );
  expect(result.name).toBe("execute_comm");
  expect(result.args.intent).toBe("COMMS.EXPECTED_INTENT");
});
```

### For Mode 3 (Regression)
Create `your-new-file.json` in `tests/e2e/scenarios/`. The compatibility-named
`yaml-loader` parses JSON and returns one `TestScenario` object:
```json
{
  "metadata": {
    "name": "Tanker example",
    "description": "Refuel request regression",
    "version": "0.1.0"
  },
  "test_cases": [
    {
      "name": "Tanker refuel request",
      "input_text": "Texaco, request refuel",
      "expected_function": "execute_comm",
      "expected_intent": "COMMS.TANKER_REQUEST_REFUEL",
      "expected_args": { "intent": "COMMS.TANKER_REQUEST_REFUEL" },
      "modes": ["ipc", "xai", "regression"],
      "ipc_payload": { "intent": "COMMS.TANKER_REQUEST_REFUEL" }
    }
  ]
}
```

Select it with `SCENARIO_FILE` in `regression.test.ts`; filenames are relative to
`scenarios/`, and the harness includes only cases with the `regression` mode:
```typescript
const SCENARIO_FILE = "your-new-file.json";
const scenario = loadScenario(SCENARIO_FILE);
const regressionCases = scenario.test_cases.filter((tc) =>
  tc.modes.includes("regression"),
);
```

---

## Known Limitations

### Historical provider experiment
Mode 2 uses the separate twelve-intent catalog described above. Its results do not qualify
production `CONVERSATION_TOOLS`, shared orchestration, or live Kiki tool round trips.

### Jester Intents
Jester tools are absent from the experiment and production conversation catalogs. Core IPC
scenarios and manual device qualification are separate from provider tool coverage.

### CI/CD Runnability
- **Mode 1 (IPC Chain)**: Requires Core running; not suitable for headless CI without Docker/container setup
- **Mode 2 (xAI Intent)**: Requires `XAI_API_KEY` and network access; skipped in CI by default
- **Mode 3 (Regression)**: Phases are skipped gracefully if prerequisites unavailable; safe for CI with partial results

For CI pipelines, use `describe.skipIf()` wrappers to conditionally skip modes based on environment:
```typescript
describe.skipIf(!process.env.XAI_API_KEY)("xAI Intent Recognition", () => {
  // Tests skipped if XAI_API_KEY unavailable
});
```

---

## Environment Variables

| Variable | Required | Purpose |
|----------|----------|---------|
| `XAI_API_KEY` | Mode 2 only | xAI Grok Realtime API authentication |
| `CORE_WS_URL` | Optional | Override Core WebSocket URL (default: `ws://127.0.0.1:7200`) |
| `CORE_BIND_ADDR` | Optional | Override bind address for the Rust Core and rio WebSocket servers (Agent WS, Audio WS). **IPv4 only** (e.g. `127.0.0.1`, `0.0.0.0`). IPv6 is not supported. Default: `127.0.0.1`. Set to `0.0.0.0` for WSL ↔ Windows cross-network access. |

All variables are loaded automatically from the repo-root `.env` file via the vitest setup (`tests/setup.ts`).

---

## Troubleshooting

### "Address in use" error
If you see "Address in use" when running tests, a zombie Core process is holding the port:
```bash
# Kill zombie processes
pkill -f kiki-cli
pkill -f bun
```

### xAI timeout
If xAI tests timeout, check:
1. `XAI_API_KEY` is set and valid
2. Network access to xAI API is available
3. Increase timeout in test (default: 30s for positive, 10s for negative)

### Core connectivity
If IPC tests fail with "connection refused":
1. Ensure Core is running: `cargo run --bin kiki-cli`
2. Verify Core is listening on `ws://127.0.0.1:7200`
3. Check firewall rules allow localhost connections

### WSL2 cross-network access
WSL2 (default NAT mode) uses a separate network stack from Windows.
If the Core runs as a Windows `.exe` and tests run in WSL, `127.0.0.1`
won't work across the boundary.

**Recommended**: Run the Linux-native Core binary for testing:
```bash
CORE_BIND_ADDR=0.0.0.0 cargo run --bin kiki-cli
```

Or add to the repo-root `.env`:
```env
CORE_BIND_ADDR=0.0.0.0
CORE_WS_URL=ws://127.0.0.1:7200
```

---

## References

- [IPC Protocol](../../../docs/ipc/core-rio.md)
- [Intent Specifications](../../../docs/specs/comms-intents.md)
- [Tool Contracts](../../../contracts/)
- [xAI Realtime API](https://docs.xai.com/api/realtime)
