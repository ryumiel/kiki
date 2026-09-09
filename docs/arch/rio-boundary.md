# Rio Boundary

This document defines the architectural boundaries and dependency rules for **Rio**.

## Definition
Rio is the orchestration layer of the system. It handles high-level intelligence, voice interaction, prompt construction, and best-effort intent recognition while remaining dependent on Core-owned contracts and state.

## Boundary Summary

- Core owns simulation adapters, world-model semantics, deterministic intent validation, and command execution.
- Rio owns conversational UX, transcription/orchestration, and tool-selection logic.
- Rio is not allowed to bypass Core contracts or recreate simulation semantics inside `rio/`.

## Conversation and media providers

Rio's internal [conversation provider boundary](../../rio/src/conversation/provider.ts)
separates orchestration from provider wire payloads, authentication and media. Grok remains
an adapter; a deterministic native-media test double exercises the future Airbridge-facing
surface. Airbridge will own native macOS audio, OpenAI credentials, WebRTC and provider-session
transport. Its current transport is not tool-capable, and live integration remains separate.

The shared validated tool path, lifecycle owners, supported subset and retry limits are
specified in [Rio architecture](../../rio/architecture.md) and [Rio README](../../rio/README.md).
The explicit macOS simulation uses real Core validation and a simulated execution boundary.
It changes no canonical Core schemas and grants Rio no simulation authority.

## Strict Boundaries
To maintain system modularity and prevent tight coupling with simulation-specific protocols, the following boundary rules are enforced:

### 1. No Simulation Dependencies
Rio **MUST NOT** have any direct dependency on:
- **DCS-BIOS**: Low-level cockpit telemetry protocol.
- **VAICOM PRO**: Comm automation and patching logic.
- **DCS Lua**: Game-side script integration.
- **DCS patcher internals**: install mutation, elevation flow, backup recovery, or patch-state management from `crates/kiki-tools`.

*Reasoning: simulation-specific logic is the sole responsibility of the Core. Rio should remain simulation-agnostic where possible.*

### 2. Contract-Only Communication
Rio communicates with the system exclusively via the Core-owned contracts and surfaces.

- **Command path**: WebSocket JSON IPC on port `7200`; see [../ipc/core-rio.md](../ipc/core-rio.md).
- **State path**: HTTP snapshot and SSE stream on port `7201`; see [unified-dcs-data-plane.md](unified-dcs-data-plane.md).
- **Authoritative Schemas**:
  - [Tool Request](../../contracts/tool-request.schema.json)
  - [Tool Response](../../contracts/tool-response.schema.json)
  - [Overlay Payload](../../contracts/overlay-payload.schema.json)
  - [Unified State](../../contracts/unified-state.schema.json)
  - [Stream Frame](../../contracts/stream-frame.schema.json)

### 3. Core-Produced State Is Authoritative

Rio must treat Core-produced state as authoritative for:

- unit normalization
- freshness and source epochs
- recipient identity and deduplication
- deterministic derived fields used for gating or blocked reasons

Rio must not:

- infer frequency units from magnitude
- recreate recipient-resolution rules from raw VAICOM data
- apply alternate freshness rules when Core already marks a source stale

When the stream emits `resync_required`, Rio must reload `GET /v1/state` and rebuild its local cache before resuming normal streaming behavior.

### 4. Forbidden Dependency Rules
In accordance with the repo's architecture dependency rules:
- **Rule**: "The AI Orchestrator (Rio) shall not invoke simulation APIs directly."
- **Enforcement**: Any addition of DCS-BIOS or VAICOM-related libraries to `rio/package.json` is strictly forbidden.

### 5. No Patcher Dependencies
Rio must not depend on the patcher implementation, patcher state files, or any Windows elevation helpers.

- Rio may surface patch status that Core already publishes through the contract-defined surfaces.
- Rio may not import patcher modules, call patcher binaries directly, or reconstruct patch planning logic locally.

*Reasoning: patch application mutates the host installation and requires platform-specific recovery guarantees. That behavior belongs outside the orchestration layer.*

## Verification
The integrity of these boundaries can be verified by:
1. **Dependency Audit**: `rg -ni "dcs.?bios|vaicom|dcs lua" rio/src rio/package.json` should not reveal direct simulation integration code in Rio.
2. **Contract Validation**: Run `npm run validate:contracts` in `rio/` to ensure the service adheres to the shared JSON schemas.
3. **State Consumption Audit**: Confirm Rio-side state clients consume [../../contracts/unified-state.schema.json](../../contracts/unified-state.schema.json) and [../../contracts/stream-frame.schema.json](../../contracts/stream-frame.schema.json) rather than recreating DCS-specific parsing logic.
