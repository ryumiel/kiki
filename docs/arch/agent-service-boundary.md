# Agent Service Boundary

This document defines the architectural boundaries and dependency rules for the **Agent Service**.

## Definition
The Agent Service is the orchestration layer of the system. It handles high-level intelligence, voice interaction, prompt construction, and best-effort intent recognition while remaining dependent on Core-owned contracts and state.

## Boundary Summary

- Core owns simulation adapters, world-model semantics, deterministic intent validation, and command execution.
- Agent Service owns conversational UX, transcription/orchestration, and tool-selection logic.
- The Agent Service is not allowed to bypass Core contracts or recreate simulation semantics inside `rio/`.

## Strict Boundaries
To maintain system modularity and prevent tight coupling with simulation-specific protocols, the following boundary rules are enforced:

### 1. No Simulation Dependencies
The Agent Service **MUST NOT** have any direct dependency on:
- **DCS-BIOS**: Low-level cockpit telemetry protocol.
- **VAICOM PRO**: Comm automation and patching logic.
- **DCS Lua**: Game-side script integration.

*Reasoning: simulation-specific logic is the sole responsibility of the Core. The Agent Service should remain simulation-agnostic where possible.*

### 2. Contract-Only Communication
The Agent Service communicates with the system exclusively via the Core-owned contracts and surfaces.

- **Command path**: WebSocket JSON IPC on port `7200`; see [../ipc/core-agent.md](../ipc/core-agent.md).
- **State path**: HTTP snapshot and SSE stream on port `7201`; see [unified-dcs-data-plane.md](unified-dcs-data-plane.md).
- **Authoritative Schemas**:
  - [Tool Request](../../contracts/tool-request.schema.json)
  - [Tool Response](../../contracts/tool-response.schema.json)
  - [Overlay Payload](../../contracts/overlay-payload.schema.json)
  - [Unified State](../../contracts/unified-state.schema.json)
  - [Stream Frame](../../contracts/stream-frame.schema.json)

### 3. Core-Produced State Is Authoritative

The Agent Service must treat Core-produced state as authoritative for:

- unit normalization
- freshness and source epochs
- recipient identity and deduplication
- deterministic derived fields used for gating or blocked reasons

The Agent Service must not:

- infer frequency units from magnitude
- recreate recipient-resolution rules from raw VAICOM data
- apply alternate freshness rules when Core already marks a source stale

When the stream emits `resync_required`, the Agent Service must reload `GET /v1/state` and rebuild its local cache before resuming normal streaming behavior.

### 4. JAP v1.1 Forbidden Dependency Rules
In accordance with **Jarvis Architecture Principles (JAP) v1.1**:
- **Rule**: "The AI Orchestrator (Agent Service) shall not invoke simulation APIs directly."
- **Enforcement**: Any addition of DCS-BIOS or VAICOM-related libraries to `rio/package.json` is strictly forbidden.

## Verification
The integrity of these boundaries can be verified by:
1. **Dependency Audit**: `rg -ni "dcs.?bios|vaicom|dcs lua" rio/src rio/package.json` should not reveal direct simulation integration code in the Agent Service.
2. **Contract Validation**: Run `npm run validate:contracts` in `rio/` to ensure the service adheres to the shared JSON schemas.
3. **State Consumption Audit**: Confirm Agent-side state clients consume [../../contracts/unified-state.schema.json](../../contracts/unified-state.schema.json) and [../../contracts/stream-frame.schema.json](../../contracts/stream-frame.schema.json) rather than recreating DCS-specific parsing logic.
