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
