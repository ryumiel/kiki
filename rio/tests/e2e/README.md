# End-to-End Testing Guide

This directory contains tests and provider experiments for Rio voice orchestration and IPC integration. Each section states its coverage limits.

## Test Modes Overview

### Mode 1: IPC Chain Test (`ipc-chain.test.ts`)
**Purpose**: Exercise representative tool-request/tool-response round trips across intent families.

**Coverage**:
- The [case list and assertions](ipc-chain.test.ts) cover a subset of COMMS, SYS, and JESTER requests.
- Requests are correlated with responses; assertions check the trace ID type, contract version,
  execution-result type, and a recognized blocked reason when execution is false.
- A valid blocked response passes. Successful DCS execution is not required.
- Round-trip latency is logged; there is no performance acceptance threshold beyond the request timeout.

Checklist lifecycle proof belongs to the private authenticated loopback fixture in
[`ws_connection.rs`](../../../crates/kiki-runtime/src/runtime/ws_connection.rs). It uses an
actual `CoreRuntime`, the production connection handler, and Core dispatch to prove strict
payload rejection plus start, duplicate-start rejection, advance, abort, and terminal-transition
rejection with response trace, version, state, and suggestion assertions. That native fixture
does not start a Core process, contact telemetry, or exercise the external Rio IPC endpoint;
Mode 1 remains the external-process round-trip and authentication-adapter proof.

The [test client](utils/ws-test-client.ts) logs response-schema validation failures as warnings
and still returns the response. Passing therefore does not establish full request/response schema
conformance or exhaustive intent/checklist execution.

**Execution limits**:
The client waits for Core's server-first handshake, then sends its `rio` handshake. When
`KIKI_IPC_TOKEN` is set, that client handshake carries the token; otherwise the field is omitted
and Core decides whether tokenless IPC is permitted. There is no authentication acknowledgement:
`connect()` only means the client handshake was sent, while each correlated tool response proves
an authenticated round trip.

Mode 1 awaits its Core reachability preflight before registering the suite. It skips only when the
endpoint is unreachable. A reachable Core that rejects the configured or deliberately invalid
credential fails its named assertion instead of becoming a skip. DCS execution still requires
separate qualification even when the IPC assertions run.

**Targeted invocation**:
```bash
KIKI_IPC_TOKEN=<fixture-token> npm test -- ipc-chain.test.ts
```

Run Core with the same fixture token for the authenticated success and invalid-token rejection
assertions. The tests do not print the token.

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
- Function call generation for two COMMS cases, one checklist case, and one system action
- Expected arguments for those cases (`intent`, `checklist_id`, `action`)
- A negative prompt that must produce no function call; the test does not assert a text response

**Prerequisites**:
- `XAI_API_KEY` environment variable set
- Network access to xAI API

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
- Regression testing against JSON scenario definitions
- Measure latency and success rates across phases

**What it tests**:
- xAI intent recognition phase (skipped if `XAI_API_KEY` unavailable)
- IPC execution phase (requires Core running)
- Per-scenario result recording (success/skip/fail)
- Scenario filtering by mode (`modes: ["regression", "xai", "ipc"]`)

**Prerequisites**:
- Rust Core running on `ws://127.0.0.1:7200`
- DCS World active
- `XAI_API_KEY` optional (tests skip xAI phase if unavailable)

**Scenario format**: the loader parses one JSON `TestScenario` object with
`metadata` and `test_cases`, even when an existing fixture uses a `.yaml` suffix.
Cases use `input_text` and `expected_args`. The harness selects cases containing
`regression` in `modes`; `xai` additionally enables the provider phase.
See [adding regression scenarios](#for-mode-3-regression) for the complete format
and loading example.

**Run individually**:
```bash
npm test -- regression.test.ts
```

---

### Mode 4: Audio Pipeline Test (`audio-pipeline.test.ts`)

This deterministic suite starts the production Rio entrypoint on an ephemeral loopback port.
It sends authenticated `ptt_start` and binary PCM16 frames through the production audio server,
conversation session, Grok adapter, and xAI realtime client. A controlled outbound provider
socket observes the client’s real wire events without connecting to xAI.

**Coverage**:

- Valid SystemAgent and fallback metadata paths preserve exact PCM base64 append order, omit
  an append for an empty final frame, and issue one commit and response for each nonempty turn.
- A completed provider response permits the next turn. Pre-ready input is dropped, while a
  fresh turn after readiness succeeds.
- Missing and incorrect upgrade tokens close with code `1008`; malformed JSON, obsolete JSON
  envelopes, and short binary headers produce no provider audio events after a processing barrier.
- The suite distinguishes its one full provider initialization from per-turn context updates;
  chunk frames do not create context updates.

`audio-preflight.test.ts` separately runs the installed locked Vitest binary against an isolated
fixture. It proves that the optional audio registrar is awaited before collection: an available
local listener executes its named body, while missing-key and unreachable-listener cases collect
as skipped. This is transport-readiness coverage, not provider authentication or live-service
qualification.

**Prerequisites and invocation**:

```bash
npm test -- audio-pipeline.test.ts audio-preflight.test.ts
```

The tests use fixture-only values, temporary directories, and loopback sockets. They require no
cloud credentials, running Rio process, Core process, or external network access. A skipped
optional-preflight fixture is an asserted readiness result; a failure in either deterministic
suite is a failure, not a coverage skip. Live xAI and device qualification remain separate.

---

## Running All Tests

```bash
# Discover all suites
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
- **Mode 4 (Audio Pipeline)**: Uses test-owned loopback sockets and fixture-only provider
  configuration; no cloud service is contacted. Environments that forbid loopback listeners
  cannot run this proof and should report that infrastructure limitation.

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
| `XAI_API_KEY` | Mode 2 | xAI Grok Realtime API authentication |
| `CORE_WS_URL` | Optional | Override Core WebSocket URL (default: `ws://127.0.0.1:7200`) |
| `KIKI_IPC_TOKEN` | Optional | Core IPC token for Mode 1 and its client handshake; use the same fixture value for Core and the test process |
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

If a reachable authenticated Core closes Mode 1 before a response, confirm that the Core process
and test process use the same non-empty `KIKI_IPC_TOKEN`. That close is an authentication failure,
not an optional-preflight skip.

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
