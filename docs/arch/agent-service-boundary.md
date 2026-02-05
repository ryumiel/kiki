# Agent Service Boundary

This document defines the architectural boundaries and dependency rules for the **Agent Service**.

## Definition
The Agent Service is the **Orchestration Layer** (the "Brain") of the system. It handles high-level intelligence, voice interaction, and intent recognition.

## Strict Boundaries
To maintain system modularity and prevent tight coupling with simulation-specific protocols, the following boundary rules are enforced:

### 1. No Simulation Dependencies
The Agent Service **MUST NOT** have any direct dependency on:
- **DCS-BIOS**: Low-level cockpit telemetry protocol.
- **VAICOM PRO**: Comm automation and patching logic.
- **DCS Lua**: Game-side script integration.

*Reasoning: Simulation-specific logic is the sole responsibility of the **Rust Core**. The Agent Service should remain simulation-agnostic where possible.*

### 2. Contract-Only Communication
The Agent Service communicates with the system exclusively via the **Core API Contracts** defined in `contracts/`.
- **Protocol**: WebSocket (JSON IPC) on port `7200`.
- **Authoritative Schemas**:
    - [Tool Request](../../contracts/tool-request.schema.json)
    - [Tool Response](../../contracts/tool-response.schema.json)
    - [Overlay Payload](../../contracts/overlay-payload.schema.json)

### 3. JAP v1.1 Forbidden Dependency Rules
In accordance with **Jarvis Architecture Principles (JAP) v1.1**:
- **Rule**: "The AI Orchestrator (Agent Service) shall not invoke simulation APIs directly."
- **Enforcement**: Any addition of DCS-BIOS or VAICOM-related libraries to `agent-service/package.json` is strictly forbidden.

## Verification
The integrity of these boundaries can be verified by:
1. **Dependency Audit**: `grep -riE "dcs.?bios|vaicom" agent-service/src/` should return 0 matches.
2. **Contract Validation**: Running `npm run validate:contracts` in `agent-service/` ensuring the service adheres to the shared JSON schemas.
