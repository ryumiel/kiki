# Implementation Plan

> Status: Draft, approved baseline.
> This plan tracks the Option A scaffold with Node/TypeScript agent, JSON contracts,
> WebSocket transport, schema-driven types, and payload-only overlay.

## Defaults locked in

- Contracts: JSON schemas + generated TypeScript/Rust types
- Transport: WebSocket with JSON messages
- Codegen: schema-driven
- Overlay: payload-only scaffold (no UI implementation yet)

## Plan

1. Contracts & schemas
   - Add JSON schemas for tool request/response and overlay payloads.
   - Add versioning and compatibility notes.
   - Keep intent catalog and blocked reasons as canonical enums.

2. Type generation
   - Generate TypeScript types in `agent-service/src/contracts/`.
   - Generate Rust types in `core/src/contracts/`.
   - Add a sync command to prevent drift.

3. Rust core foundation
   - Expand `ContextSnapshot` with required fields.
   - Implement phase heuristics.
   - Add rule engine gating and cooldown logic.
   - Enforce allowlisted tool execution with blocked reasons.

4. Agent service foundation
   - Implement WebSocket client/server for core↔agent messages.
   - Add handshake and version checks.
   - Add intent recognition stub + tool call dispatch.

5. Overlay payloads
   - Define overlay payload models (subtitle, comms card, checklist widget).
   - Serialize payloads from core and emit to logs.
   - Add “why blocked” explanation fields.

6. Comms + checklist data
   - Convert spec sheets into machine-readable intent/checklist definitions.
   - Implement rubric + templating skeletons on the agent side.
   - Implement checklist runtime on the core side.

7. Integration & telemetry
   - Route WS messages between core and agent.
   - Add trace IDs and latency timestamps.
   - Implement a health check.

8. Testing harness
   - Core: snapshot simulator + expected outcomes.
   - Agent: transcript simulator + expected tool requests.
   - Golden tests for blocked reasons and gating.

9. Build/run scripts
   - Add dev scripts for both services.
   - Document local run sequence.
   - Add optional CI checks.

## Local Run

- Core: `cargo run -p naval-aviation-core`
- Agent: `npm install` then `npm run dev` in `agent-service`
- Validate contracts: `npm run validate:contracts` in `agent-service`
- Simulate agent transcripts: `npm run simulate:transcripts` in `agent-service`
- IPC smoke test: `powershell -ExecutionPolicy Bypass -File scripts/run-ipc-smoke.ps1`
- Core schema check: `cargo check -p naval-aviation-core`

## Troubleshooting

- If Rust builds fail, launch `scripts/run-ipc-smoke.ps1` to use VS Dev Shell.
- Ensure MSVC build tools are installed to avoid `link.exe` conflicts.

## Validation Notes

- `npm run validate:contracts` passes with Ajv 2020 draft.
- `cargo check -p naval-aviation-core` passes with unused/deprecated warnings.

## Progress

- [x] Option A scaffold created (core + agent + shared contracts + docs).
- [x] Step 1: Contracts & schemas
- [x] Step 2: Type generation
- [x] Step 3: Rust core foundation
- [x] Step 4: Agent service foundation
- [x] Step 5: Overlay payloads
- [x] Step 6: Comms + checklist data
- [x] Step 7: Integration & telemetry
- [x] Step 8: Testing harness
- [x] Step 9: Build/run scripts

## Follow-up Plan

- [x] Add CI workflow for core and agent builds.
- [x] Validate intent and checklist contract data.
- [x] Scaffold LiveKit config module.
- [x] Harden WebSocket handshakes and health checks.

## Phase 2: IPC and Tool Execution

- [x] Send transcript payloads from core to agent.
- [x] Receive tool requests and return tool responses.
- [x] Log tool responses on the agent side.

## Phase 3: Tool Contract Enforcement

- [x] Add runtime schema validators for tool payloads.
- [x] Validate tool requests and responses in agent transport.

## Phase 4: Tool Execution + LiveKit Wiring

- [x] Emit overlay cards for tool execution results.
- [x] Attempt LiveKit connection when config is present.

## Phase 5: Tool Gating + Slot Extraction (Comms-first)

- [x] Add regex slot extraction for comms intents.
- [x] Mock recipient/radio availability in core gating.
- [x] Emit blocked reasons and corrected lines on comms cards.

## Phase 6: IPC Contract Hardening

- [x] Validate tool payloads in core transport.
- [x] Add trace IDs + latency logging for IPC.

## Phase 7: Checklist Runtime Integration

- [x] Wire checklist state machine to rule outcomes.
- [x] Emit checklist overlay payloads.

## Phase 8: LiveKit Minimal Lifecycle

- [x] Log LiveKit connection status and expose health.

## Phase 9: Observability + Docs

- [x] Standardize intent/tool logging format.
- [x] Update docs with new flows and run commands.

## Phase 10: Core/Agent IPC Robustness

- [x] Add graceful handling for invalid tool payloads (log + block reason).
- [x] Standardize core ↔ agent message envelope logging.

## Phase 11: Slot Extraction Enhancements

- [x] Expand regex rules for callsigns and numeric cues.
- [x] Validate required slots before tool request send.
- [x] Provide missing-slot payloads for UX.

## Phase 12: Checklist Execution Logic

- [x] Auto-advance checklist steps with telemetry.
- [x] Accept voice-driven checklist commands.
- [x] Emit checklist overlay updates on step change.

## Phase 13: LiveKit Health + Telemetry

- [x] Expose connection health status.
- [x] Add periodic health ping logs.

## Phase 14: Documentation + CI Harden

- [x] Document slot rules and checklist flow.
- [x] Add troubleshooting notes for Windows toolchain.
- [x] Add IPC smoke retry logic in CI.

## Phase 15: DCS-BIOS Integration

- [x] Implement DCS-BIOS binary protocol parser with sync detection.
- [x] Add 64KB memory map for cockpit state.
- [x] Define F-14B address mappings (25+ fields).
- [x] Implement telemetry extraction with unit conversion.
- [x] Add UDP multicast listener (239.255.50.10:5010).
- [x] Create replay harness for captured test data.
- [x] Wire DCS-BIOS → ContextSnapshot in ingest module.
- [x] Verify with captured F-14B hot start data.

## Phase 16: xAI Voice Agent Integration

- [x] Create XaiRealtimeClient with WebSocket connection.
- [x] Define naval aviation tools (execute_comm, run_checklist, system_action).
- [x] Configure session with Grok-2 Realtime model.
- [x] Implement function call handling with callbacks.
- [x] Add dotenv for environment variable loading.
- [x] Wire function calls to AgentCoordinator.

## Phase 17: E2E Comm Flow

- [x] Create AgentCoordinator to bridge xAI → Core.
- [x] Map xAI function calls to ToolRequest messages.
- [x] Handle tool responses and return to xAI.
- [x] Add auto-reconnect to core on connection loss.

## Phase 18: Desktop Overlay

- [x] Scaffold Electron application with Vite + React.
- [x] Create transparent always-on-top window.
- [x] Implement WebSocket client to receive overlay payloads.
- [x] Create overlay components (Subtitle, CommCard, Checklist, Warning).
- [x] Add system tray with show/hide toggle.
- [x] Style for VR-friendly visibility.

## Phase 19: System Actions

- [x] Implement seat reset action (F12 key on Windows).
- [x] Implement overlay toggle action (IPC stub).
- [x] Add per-intent cooldown tracking.
- [x] Add global kill switch support.
- [x] Add winapi dependency for Windows key simulation.

## Phase 20: Persistent Core Loop

- [x] Add tokio runtime with async main.
- [x] Create CoreRuntime struct managing all state.
- [x] Implement async UDP listener for DCS-BIOS multicast.
- [x] Implement async WebSocket server for agent IPC.
- [x] Use tokio::select! for concurrent event handling.
- [x] Add graceful shutdown on Ctrl+C.
- [x] Process telemetry updates and evaluate rules at 10Hz.
- [x] Handle agent connections/disconnections without restart.

---

## MVP Status

**MVP COMPLETE** 🎉

All core components for a minimum viable product have been implemented:

### Completed ✅

| Component | Status | Notes |
|-----------|--------|-------|
| Contracts & schemas | ✅ Done | JSON schemas + generated types |
| Type generation | ✅ Done | TypeScript + Rust codegen |
| Rust core foundation | ✅ Done | Context, rules, gating, cooldowns |
| Agent service foundation | ✅ Done | WebSocket IPC, handshake, health |
| Overlay payloads | ✅ Done | Subtitle, comm card, checklist |
| Comms + checklist data | ✅ Done | Intent definitions, rubrics, steps |
| Integration & telemetry | ✅ Done | Trace IDs, latency logging |
| Testing harness | ✅ Done | Snapshot + transcript simulators |
| DCS-BIOS integration | ✅ Done | Real telemetry from DCS World |
| xAI voice agent | ✅ Done | Grok-2 Realtime with function calling |
| E2E comm flow | ✅ Done | xAI → Agent → Core → Tool execution |
| Desktop overlay | ✅ Done | Electron app with React components |
| System actions | ✅ Done | Seat reset + overlay toggle |
| Persistent core loop | ✅ Done | Async runtime with tokio |

### Post-MVP 🔄

| Component | Priority | Description |
|-----------|----------|-------------|
| VR overlay | LOW | OpenXR layer |
| Audio capture | MEDIUM | Browser/Electron mic → xAI |
| Multi-aircraft | LOW | Support for other modules |

### MVP Definition ✅

A minimal "it works" milestone requires:

1. **VR/Desktop overlay** showing subtitles + checklist + comm card ✅
2. **DCS telemetry** driving checklist auto-advance and coaching ✅
3. **One comm automation** (tanker refuel request) with gating ✅
4. **Two system actions** with confirmations and kill switch ✅
5. **Event logging** for review ✅
6. **Persistent core** running continuously ✅

### Running the System

**Prerequisites:**
- DCS World with DCS-BIOS installed
- Node.js 18+
- Rust toolchain (use VS Dev Shell on Windows)

**Start the services:**

```bash
# Terminal 1: Core (from VS Dev Shell on Windows)
cd core
cargo run

# Terminal 2: Agent service
cd agent-service
npm install
npm run dev

# Terminal 3: Desktop overlay
cd desktop-overlay
npm install
npm run electron:dev
```

### Next Steps

1. Test full E2E flow with DCS World running
2. Add browser audio capture for voice input
3. Add VR overlay via OpenXR (post-MVP)

---

## Test Coverage

### Rust Core Tests (57 tests)

| Module | Tests | Description |
|--------|-------|-------------|
| `core/src/rules.rs` | 8 | Rule evaluation, intent gating, blocklist matching |
| `core/src/context.rs` | 14 | ContextSnapshot, telemetry updates, field accessors |
| `core/src/tool_bridge.rs` | 13 | Tool execution, cooldowns, validation |
| `core/src/checklists/mod.rs` | 12 | Checklist state machine, step advancement |
| `core/src/dcs_bios/checkpoint.rs` | 7 | Flight phase checkpoints, telemetry replay validation |
| `core/src/ingest.rs` | 3 | DCS-BIOS → ContextSnapshot conversion |

**Run command:**
```powershell
powershell -ExecutionPolicy Bypass -File scripts/run-tests.ps1
```

### TypeScript Agent Tests (106 tests)

| Module | Tests | Description |
|--------|-------|-------------|
| `agent-service/src/agent/intent.test.ts` | 24 | Intent recognition, classification |
| `agent-service/src/agent/slots.test.ts` | 30 | Slot extraction, regex parsing |
| `agent-service/src/agent/grading.test.ts` | 16 | Grading algorithm, scoring |
| `agent-service/src/agent/templates.test.ts` | 18 | Gold line rendering, templates |
| `agent-service/src/transport/ws.test.ts` | 18 | IPC protocol, envelope serialization |

**Run command:**
```bash
cd agent-service && npm test
```

### Checkpoint Tests

The checkpoint sampler (`core/src/dcs_bios/checkpoint.rs`) defines 6 flight phases for E2E validation:

| Checkpoint | Offset | Expected Phase | WoW | Gear | IAS Range |
|------------|--------|----------------|-----|------|-----------|
| Cold Start | 686s | Startup | ✓ | Down | 0-5 kt |
| Taxi | 834s | Taxi | ✓ | Down | 5-30 kt |
| Takeoff | 931s | Takeoff | ✗ | Up | 120-300 kt |
| Enroute | 1087s | Enroute | ✗ | Up | 200-600 kt |
| Approach | 1561s | Approach | ✗ | Down | 100-200 kt |
| Landing | 1687s | Startup | ✓ | Down | 0-50 kt |

**Test data location:** `test-data/dcs-bios/dcsbios_data_cold_start_takeoff_land_full.json`

### CI Workflow

Tests run automatically on push/PR via GitHub Actions:
- `.github/workflows/ci.yml` - Runs both Rust and TypeScript tests
