# Rio Boundary

This document defines the architectural boundaries and dependency rules for **Rio**.

## Definition
Rio is the orchestration layer of the system. It handles high-level intelligence, voice interaction, prompt construction, and best-effort intent recognition while remaining dependent on Core-owned contracts and state.

## Boundary Summary

- Core owns simulation adapters, world-model semantics, deterministic intent validation, and command execution.
- Rio owns conversational UX, transcription/orchestration, and tool-selection logic.
- Rio is not allowed to bypass Core contracts or recreate simulation semantics inside `rio/`.

## Conversation and media providers

The implemented [conversation provider boundary](../../rio/src/conversation/provider.ts)
separates orchestration from provider wire payloads, authentication and media. Grok is
the current live adapter; the deterministic native-media adapter is an offline test
double. Neither implements the native-client service described below.

[ADR-021](../adr/conversation-provider-and-core-simulation.md) assigns the intended
OpenAI Realtime session directly to Rio. Airbridge in Kiki mode owns physical devices
and presentation, while Rio owns client admission, conversation policy, provider
operations and credentials. Core remains the only cockpit authority. This is an
accepted transition, not a description of shipped OpenAI/client support.

```mermaid
flowchart LR
    A[Airbridge Kiki client] <-->|Client control and media| R[Rio session service]
    R <-->|Rio-owned provider adapter| O[OpenAI Realtime]
    R <-->|Protected Core control and state| C[Core runtime]
    C <--> D[DCS adapters]
    C <--> W[Windows local speech and VR]
```

The diagram shows intended ownership. Client and provider transport choices are
independent. Provider WebSocket and native WebRTC inside Rio, including a supervised
headless worker, remain options; no library has been selected. Airbridge's standalone
provider modes are separate from Kiki mode and must not open a competing session.
The [native-client behavior spec](../specs/native-client-voice-session.md) owns Start,
End, PTT, ownership, playback, reconnect and observed action outcomes.

The first target is Airbridge, Rio and simulated Core on one Mac. The distributed
target leaves Core/DCS on Windows and puts Rio/Airbridge on the Mac, using protected
existing Core control/state interfaces. Raw DCS relay, moving WorldModel to macOS,
and a general extension platform are not prerequisites. Existing Windows local/Grok
operation remains supported independently of the new path; a Mac-only worker would
not establish Windows OpenAI availability.

Deployment must select one Rio owner: local runtime supervision or an external
service, never both. Simulation already omits supervision; an external-owner path
for the ordinary runtime is future work. Client, Rio, provider and Core synchronization
health remain separately observable. Client pairing, provider authentication and
Core peer authorization are separate trust boundaries. Loopback is the initial bind
policy; cross-host links require authenticated encryption and explicit peers.
The exact client/worker protocols and their companion IPC definitions remain deferred
until design settles and approval is obtained under the
[contract registry](../../contracts/README.md).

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
Rio communicates with Core exclusively via the Core-owned contracts and surfaces.
The intended native-client boundary grants clients no direct Core tool access.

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
