# End-to-End Testing Guide

This directory contains three complementary test modes for validating the Agent Service's voice orchestration, intent recognition, and IPC integration with the Rust Core.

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
**Purpose**: Validate xAI Grok Realtime API intent recognition and function call generation.

**When to use**:
- Verify that xAI correctly maps pilot utterances to `NAVAL_AVIATION_TOOLS` functions
- Test positive cases (valid intents) and negative cases (out-of-scope utterances)
- Validate function call parameter extraction

**What it tests**:
- xAI Realtime API connectivity and session management
- Function call generation for 12 comm intents (Jester intents excluded)
- Negative test: xAI rejects non-tool utterances with text response
- Parameter extraction (`recipient`, `callsign`, `position`, `fuel_state`)

**Prerequisites**:
- `XAI_API_KEY` environment variable set
- Network access to xAI API
- Rust Core running (for context isolation)

**Known Limitations**:
- **xAI Enum Drift**: xAI's training data includes 6 phantom intents not in the generated Agent contract intents (`rio/src/contracts/index.ts`):
  - `COMMS.TANKER_REJOIN` (phantom)
  - `COMMS.AWACS_BOGEY_DOPE` (phantom)
  - `COMMS.MARSHAL_CHECKIN` (phantom)
  - `COMMS.TOWER_INBOUND` (phantom)
  - `COMMS.TOWER_GEAR_CHECK` (phantom)
  - `COMMS.WINGMAN_TALLY` (phantom)
  - `COMMS.WINGMAN_VISUAL` (phantom)
  
  Additionally, 7 generated Agent contract intents are missing from xAI's enum:
  - `COMMS.TANKER_READY_PRECONTACT`
  - `COMMS.ATC_INBOUND`
  - `COMMS.CASE_I_INITIAL`
  - `COMMS.TOWER_TAKEOFF_REQUEST`
  - `COMMS.WINGMAN_REJOIN`
  - `COMMS.WINGMAN_ENGAGE_BANDITS`
  - `COMMS.GROUND_POWER_ON`
  
  **Mitigation**: The test suite only validates the 12 intents that xAI can reliably produce. Enum drift is expected and will require periodic retraining or prompt engineering to resolve.

- **Jester Intents Untestable**: xAI has no Jester functions in `NAVAL_AVIATION_TOOLS`, so Jester intents (`JESTER.*`) cannot be tested via xAI Mode 2. Use Mode 3 (regression harness) with IPC-only phases for Jester validation.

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
  expect(result.function.name).toBe("execute_comm");
  expect(result.function.arguments.intent).toBe("COMMS.EXPECTED_INTENT");
});
```

### For Mode 3 (Regression)
Create a new YAML file in `tests/e2e/scenarios/`:
```yaml
- name: "Descriptive test name"
  transcript: "Pilot utterance"
  modes: ["xai", "ipc"]
  expected_intent: "COMMS.INTENT_NAME"
  expected_function: "execute_comm"
  slots:
    recipient: "Callsign"
    callsign: "Pilot"
```

Then load it in `regression.test.ts`:
```typescript
const scenarios = [
  ...loadScenario("scenarios/existing.yaml"),
  ...loadScenario("scenarios/your-new-file.yaml"),
];
```

---

## Known Limitations

### xAI Enum Drift
The xAI Grok Realtime API's training data includes intents not in the generated Agent contract list and vice versa. This is expected and documented above. The test suite validates only the 12 intents that xAI reliably produces.

### Jester Intents
Jester intents (RWR, radar, weapons, navigation, datalink, countermeasures) are not available in xAI's `NAVAL_AVIATION_TOOLS`. These intents can only be tested via:
1. **Mode 3 (IPC-only)**: Define scenarios with `modes: ["ipc"]` and `expected_function: null`
2. **Manual testing**: Use the Kiki App or CLI to send Jester intents directly to the Core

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

- [IPC Protocol](../../../docs/ipc/core-agent.md)
- [Intent Specifications](../../../docs/specs/comms-intents.md)
- [Tool Contracts](../../../contracts/)
- [xAI Realtime API](https://docs.xai.com/api/realtime)
