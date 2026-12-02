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
Mode 1 exercises the real Rust CoreRuntime and production WebSocket handler in a test-owned subprocess.

The [test client](utils/ws-test-client.ts) logs response-schema validation failures as warnings
and still returns the response. Passing therefore does not establish full request/response schema
conformance or exhaustive intent/checklist execution.

**Execution limits**:
The client waits for Core's server-first handshake, then sends its `rio` handshake with
an explicit token: the generated fixture token in ordinary tests, or `KIKI_IPC_TOKEN`
for deliberately selected live IPC. There is no authentication acknowledgement:
`connect()` only means the client handshake was sent, while each correlated tool response proves
an authenticated round trip.

Mode 1 starts a private Rust runtime test subprocess through
[`core-fixture.ts`](utils/core-fixture.ts). The child binds and retains a loopback TCP
listener on port `0`, reports its address after setup, and accepts a fixture-only token.
The client receives both values explicitly. Setup errors fail the suite; they never select
an installed Core. Every IPC and invalid-token assertion runs without DCS or a running Core.
The fixture starts no telemetry listeners or VAICOM sender. It dispatches through the real
CoreRuntime with synthetic empty world state; a valid blocked response is still a pass.
The [runtime command bench](../../../crates/kiki-runtime/tests/README.md#parked-f-14b-taxi-command-bench)
separately proves the queue, executor and serialized UDP command path.

**Targeted invocation from the repository root**

```bash
npm run test:shared-fixtures -- rio/tests/e2e/ipc-chain.test.ts
```

Cargo and the Rust workspace prerequisites are required. Vitest session setup
prebuilds the private runtime test executable once, before selected E2E suites
start their test timeouts. Focused unit suites require no peer build. CI can run
`node scripts/prepare-core-peer.cjs` from the repository root first and set
`KIKI_RIO_E2E_PEER_MANIFEST` to the resulting `target/ci/rio-peer.json`; an explicit
manifest is verified without regeneration. The per-test helper verifies the
checkout, host/toolchain, target directory, features and executable digest, then
launches the recorded executable without invoking Cargo. It waits for a bounded
readiness record, closes stdin and waits for child shutdown on teardown. Connection handlers are signalled and joined. Readiness,
authentication and child-exit failures are test failures; there is no availability skip.

For deliberate live IPC qualification only, set `KIKI_E2E_LIVE_CORE=1` together with an
explicit `CORE_WS_URL` and nonempty `KIKI_IPC_TOKEN`. The helper then uses that supplied
endpoint and does not own or stop its process. A live request can execute simulator commands;
ordinary tests never enable this mode merely because an installed Core is reachable.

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

**Historical v2 package invocation**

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
- IPC phase against a separate owned Rust Core fixture
- Per-scenario result recording (success/skip/fail)
- Scenario filtering by mode (`modes: ["regression", "xai", "ipc"]`)

**Prerequisites**:
- Cargo and the Rust workspace prerequisites; no running Core or DCS is required
- `XAI_API_KEY` optional (tests skip xAI phase if unavailable)

**Scenario format**: the loader parses one JSON `TestScenario` object with
`metadata` and `test_cases`, even when an existing fixture uses a `.yaml` suffix.
Cases use `input_text` and `expected_args`. The harness selects cases containing
`regression` in `modes`; `xai` additionally enables the provider phase.
See [adding regression scenarios](#for-mode-3-regression) for the complete format
and loading example.

**Historical v2 package invocation**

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

**Historical v2 package invocation**

```bash
npm test -- audio-pipeline.test.ts audio-preflight.test.ts
```

The tests use fixture-only values, temporary directories, and loopback sockets. They require no
cloud credentials, running Rio process, Core process, or external network access. A skipped
optional-preflight fixture is an asserted readiness result; a failure in either deterministic
suite is a failure, not a coverage skip. Live xAI and device qualification remain separate.

---

## Historical Rio package commands

These commands describe the retired v2 package. Use the root shared-fixture command above for the current IPC chain.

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
- **Mode 1 (IPC Chain)**: Uses an owned ephemeral Rust Core fixture; no installed service is contacted
- **Mode 2 (xAI Intent)**: Requires `XAI_API_KEY` and network access; skipped in CI by default
- **Mode 3 (Regression)**: IPC assertions use an owned fixture and fail on setup errors; optional provider phases retain their stated prerequisites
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

Fixture selection and explicit live-target requirements are owned by
[`core-fixture.ts`](utils/core-fixture.ts); the table below is a selected guide.

| Variable | Required | Purpose |
|----------|----------|---------|
| `XAI_API_KEY` | Mode 2 | xAI Grok Realtime API authentication |
| `KIKI_E2E_LIVE_CORE` | Explicit live IPC only | Set to `1` to use the supplied live target instead of the owned fixture |
| `CORE_WS_URL` | Live IPC only | Explicit target URL; required in live mode, unused by ordinary IPC fixtures |
| `KIKI_IPC_TOKEN` | Live IPC only | Required credential for the explicitly selected live Core; ordinary fixtures generate their own token |
| `CORE_BIND_ADDR` | Optional | Override bind address for the Rust Core and rio WebSocket servers (Agent WS, Audio WS). **IPv4 only** (e.g. `127.0.0.1`, `0.0.0.0`). IPv6 is not supported. Default: `127.0.0.1`. Set to `0.0.0.0` for WSL ↔ Windows cross-network access. |

All variables are loaded automatically from the repo-root `.env` file via the vitest setup (`tests/setup.ts`).

---

## Troubleshooting

### Fixture startup or shutdown failure

Keep Cargo and native build prerequisites available. Ordinary IPC fixtures bind port `0`
and never reuse installed endpoints. Treat a readiness timeout, build failure or unjoined
child as a test failure; do not stop unrelated Core, DCS or VoiceAttack processes to retry.

### xAI timeout
If xAI tests timeout, check:
1. `XAI_API_KEY` is set and valid
2. Network access to xAI API is available
3. Increase timeout in test (default: 30s for positive, 10s for negative)

### Explicit live Core connectivity

When deliberately using live IPC mode, confirm the explicitly supplied URL and token match
the selected Core. Authentication rejection remains a failure. Ordinary fixture tests do not
need these settings and do not inspect installed services.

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
