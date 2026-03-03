# UI Observability Spec (Frontend ↔ Core)

## User-Facing UX Views (The Pilot's Perspective)

While the signal inventory below details data grouped by backend origin, UI designers and frontend developers should think about this data in terms of **UX Domains** or **Cockpit Dashboards**. This is what the pilot needs to see and feel:

### View A: Voice Interaction & Confidence (The "Am I Understood?" HUD)
*Goal: Provide immediate, low-latency visual reassurance while the pilot is holding the PTT button.*
**Coverage (UX-facing proposed signals):** Local recognition partials; Final recognized sentence + confidence; Fallback engaged; Active PTT session lifecycle; Has listener / can transmit; Recognition/dispatch overlays.
- **Who am I talking to?** Derived from PTT context + Available Recipients (e.g., "Transmitting on UHF: ATC").
- **What is Jarvis hearing right now?** Local Vosk partial transcripts continuously updating (e.g., subtitles rapidly showing: *"request... request refuel"*).
- **Did Jarvis understand me?** Final matched intent & confidence, usually triggering a brief color change (e.g., green for success) and displaying the recognized command.
- **Is the AI taking over?** If local Vosk fails, an explicit UI state should appear indicating "Fallback engaged" (e.g., *"Routing to Agent..."*).

### View B: Tactical Comms & Situational Awareness (The "Radio Panel")
*Goal: Give the pilot a clear picture of their radio state and recent communications without looking down at the physical cockpit modules.*
**Coverage (UX-facing proposed signals):** Transcript extensibility (P2) for `local_recognition` entries in the unified log.
- **My Radios:** Which radios are powered on, their active frequencies, and modulation.
- **The Contact Roster:** Who is actually listening on this frequency right now? (e.g., "Carrier Washington, Wingman").
- **The Unified Log (Transcripts):** A single, readable timeline that blends:
  1. What the pilot requested.
  2. What the AI/Agent said back.
  3. In-game DCS radio chatter intercepted from the game.

### View C: Action & Execution Feedback (The "Did It Work?" Overlays)
*Goal: Confirmation that a voice command actually translated into a DCS action, delivered without breaking VR immersion.*
**Coverage (UX-facing proposed signals):** Session correlation (P0) + Recognition/dispatch overlays to correlate voice → tool → overlay in VR.
- **Success Confirmations:** Comms Card overlays that pop up briefly (e.g., "Seat Reset Executed" or "Jester Context Menu triggered").
- **Blocked Actions (Why it failed):** Human-readable error states instead of raw codes (e.g., *"Failed to contact AWACS: Radio 2 is off"* instead of "Blocked: 403").
- **Active Checklists:** Dynamic checklists that tick themselves off as the user asks the system for status updates or completes phases of flight.

### View D: System Health & Pre-flight Checks (The "Green Light" Dashboard)
*Goal: A dedicated troubleshooting screen so the user knows the system is ready *before* they put the VR headset on.*
**Coverage (UX-facing proposed signals):** Audio capture active; Agent round-trip / last transcript time; Launcher → Agent audio session connected.
- **Telemetry Vitals:** Is DCS-BIOS connected? Is the simulation active or paused?
- **Audio Pipeline:** Is the microphone actually picking up audio, or is it muted at the OS level? (Visualized via audio frame capture active indicators).
- **Agent Connectivity:** Is the cloud AI reachable, or is the user restricted to local Vosk commands only?

## UX View Alignment (MVP Wiring)

This section maps each pilot-facing View to the minimum set of signals in this catalog that must exist on **Tauri IPC** (production surface). SSE items are optional secondary surfaces for external tooling.

- **View A ("Am I understood?")**
  - Who am I talking to? → **Comms snapshot** + **Recipients available** (Unified State via Tauri Command: `get_core_state`)
  - What is Jarvis hearing right now? → **Local recognition partials** (Tauri Event: `recognition-partial`; VR `subtitle` widget)
  - Did Jarvis understand me? → **Final recognized sentence + confidence** (Tauri Event; optionally persisted as transcript category `local_recognition`)
  - Is the AI taking over? → **Fallback engaged** (Tauri Event; can also be rendered as a transient overlay)

- **View B ("Radio panel")**
  - My radios → **Selected radio / tuned frequency / modulation / guard** (Unified State)
  - Contact roster → **Recipients available on current frequency** (Unified State)
  - Unified log → **In-game radio messages** + **Agent transcript stream** (+ **Transcript extensibility** for local recognition)

- **View C ("Did it work?")**
  - Success/blocked confirmations → **VR overlay widgets** (`comms_card`) and/or desktop overlay notifications (toast) + **Blocked/gated execution reason**
  - End-to-end correlation (voice → tool → overlay) → **Session correlation model (P0)**
  - Checklists → **VR overlay widgets** (`checklist`) (feature-specific producers are out of scope for this catalog)

- **View D ("Green light")**
  - Telemetry vitals → **Source stale/connected/epoch changed** (Unified State)
  - Audio pipeline readiness → **Audio capture active** (and optionally future debug metrics)
  - Agent connectivity/freshness → **Agent connected status** (+ **Agent round-trip / last transcript time**)

## Purpose
This document catalogs the **UI-consumable signals** Jarvis can expose (or could reasonably expose) for:
- the desktop UI (Tauri launcher)
- VR overlays (OpenXR layer / shared memory)
- debugging and test tooling

It is intentionally **contract-first**: field-level shapes live in `contracts/`. This doc focuses on *what to show*, *where it comes from*, *how to subscribe*, and *which transport carries each signal*.

## Primary Surfaces

```mermaid
flowchart LR
    Core[Core Runtime]
    UI[Tauri Launcher\nDesktop UI]
    VR[VR OpenXR Layer]
    Agent[Agent Service]
    Ext[External Tooling\n(Planned)]
    
    Core <-->|Tauri IPC\n<1ms| UI
  Core <-->|WebSocket 7200\nTool Execution (ToolRequest/ToolResponse)| Agent
  UI <-->|WebSocket 8080\nMic Audio Stream| Agent
    UI -->|VR Shared Memory\nTriple-buffered| VR
    Core -->|HTTP/SSE 7201\n~50ms Latency| Ext
```

### Tauri IPC (Desktop UI)
The launcher does **not** consume SSE. All data flows through in-process Tauri IPC:
- **Polling:** `invoke("get_core_state")` at 2s intervals (same `build_unified_state()` as the HTTP API).
- **Push events:** `overlay-trigger` (toast-style notification), `transcript-event`, `agent-status` via Tauri Events.
- **Latency:** <1ms (in-process Rust → serde → TypeScript).

### HTTP + SSE (Core — port 7201)
Currently has **no active consumers**; exists for future external tooling and debugging.
- `GET /health` — process health check.
- `GET /v1/state` — full unified state snapshot.
- `GET /v1/stream` — Server-Sent Events stream of `StreamFrame` updates (max 8 concurrent clients; 9th gets `503`).
- `GET /v1/transcripts` — transcript history (ring buffer, capacity 500).
- `GET /v1/briefing` — current mission briefing summary.
- `POST /v1/subscriptions` — subscribe/unsubscribe server-side topics (tooling/debug).
- `POST /v1/command` — submit a tool request (auto-generates `traceId` if absent).

SSE lanes: `telemetry` (coalesced at 250ms), `state` (delta-coalesced), `event` (no coalescing), `status` (typed `kind` discriminator).

### WebSocket (Core <-> Agent — port 7200)
- Tool execution (ToolRequest/ToolResponse) and agent transcript/status streaming.
- Pilot mic audio streaming is **not** on this socket; it is Launcher → Agent on port 8080 (see [Launcher -> Agent Audio](../../ipc/launcher-agent-audio.md)).

### VR Shared Memory (Windows)
- Desktop UI publishes the latest overlay state for VR consumption.
- Fixed 32-widget slot limit; 3 widget kinds (`subtitle`, `comms_card`, `checklist`).
- Triple-buffered 2048×2048 RGBA atlas; auto-dismiss TTL per widget.

## Consumer Capability Matrix

| Capability | Tauri IPC | SSE (7201) | VR shmem |
|---|---|---|---|
| Latency | <1ms (in-process) | ~50ms (HTTP/TCP) | ~3ms (mmap) |
| Structured types | Rust → serde → TS | JSON text | Fixed-layout C struct |
| Backpressure | Tokio channel (drops on UI freeze) | Broadcast cap 64 + `resync_required` on lag | Triple-buffer (lossy, latest-wins) |
| Widget budget | Unlimited | N/A | 32 slots max |
| Has consumers today | **Yes** | **No** (planned) | **Yes** |

## Contract(s)
Do not restate fields here; refer to the authoritative schemas:
- [Unified State](../../../contracts/unified-state.schema.json)
- [Stream Frame](../../../contracts/stream-frame.schema.json)
- [Transcripts Response](../../../contracts/transcripts-response.schema.json)
- [PTT Start](../../../contracts/ptt-start.schema.json)
- [Overlay Payload](../../../contracts/overlay-payload.schema.json)
- [Tool Request](../../../contracts/tool-request.schema.json)
- [Tool Response](../../../contracts/tool-response.schema.json)
- [Blocked Reasons](../../../contracts/blocked-reasons.json)
- [VR Overlay Shared Memory](../../../contracts/vr-overlay-shmem.schema.json)

Behavioral overview of these channels:
- [Core <-> Agent Service](../../ipc/core-agent.md)
- [Launcher -> Agent Audio](../../ipc/launcher-agent-audio.md) (audio transport protocol; health signals are in the catalog below)
- [VR Overlay Shared Memory](../../ipc/vr-overlay-shmem.md)

## Session Correlation Model

A single PTT press-to-overlay lifecycle is traced via a `session_id` (UUID) generated at PTT press in the speech orchestrator. This ID threads through:

```mermaid
sequenceDiagram
    participant Speech as Speech Orchestrator
    participant Dispatch as PttDispatcher
    participant WS as WebSocket Bridge
    participant Agent
    participant VR as Overlay Subsystem

    Speech->>Dispatch: RecognitionResult (session_id: UUID)
    Dispatch->>WS: dispatch_tool_request()
    Note over Dispatch,WS: session_id maps to ToolRequest.traceId
    WS->>Agent: ToolRequest (traceId: UUID)
    Agent-->>WS: ToolResponse (traceId: UUID)
    WS->>VR: Overlay::render_*()
    Note over VR: traceId maps to OverlayPayload.traceId
```

  **Current state:** The Vosk `session_id` exists but is confined to the speech module. `ToolRequest.traceId` is hardcoded `None` on the local dispatch path; `OverlayPayload.traceId` is always `None`. The HTTP `/v1/command` handler auto-generates a separate `traceId` for externally-submitted requests.

**Resolution (P0):** For PTT-driven actions, thread the Vosk `session_id` through `RecognitionResult` → `dispatch_tool_request()` → `ToolRequest.traceId` → `ToolResponse.traceId` → `Overlay::render_*()`. No schema changes needed — all `traceId` fields already exist. Externally-submitted requests (`POST /v1/command`) can continue to provide their own `traceId` (or rely on auto-generation) without sharing the Vosk session UUID. See [Roadmap](#roadmap) below.

> **Note:** The bridge audio stream `session_id: u64` (monotonic counter for WS audio frame multiplexing) is a separate transport-level concept and MUST NOT be unified with the Vosk session UUID.

## Event Payload Typing

The SSE `statusFrame.payload` is properly typed with a `kind` discriminator (`resync_required`, `source_connected`, `source_stale`, `source_epoch_changed`). The `eventFrame.payload` is schema-opaque (`serde_json::Value` / `additionalProperties: true`), but the server currently injects an `eventType` string into `event` payloads.

**Resolution (P1):** Standardize a single discriminator for `eventFrame.payload`.

Preferred: add a `kind` discriminator in [stream-frame.schema.json](../../../contracts/stream-frame.schema.json), mirroring the `statusFrame` pattern (and update the server to emit `kind`; optionally keep `eventType` during transition):

```json
"payload": {
  "type": "object",
  "properties": {
    "kind": { "type": "string", "enum": ["radio_message", "recognition_final", "tool_dispatched", "tool_blocked", "fallback_engaged", "ambiguous_recipient"] }
  },
  "required": ["kind"],
  "additionalProperties": true
}
```

This SHOULD land before any new event types are emitted. Zero SSE consumers exist today, so this is not a breaking change. Per-kind payload schemas can be added incrementally as `$defs`.

## Catalog
Each item below is annotated as:
- **Implemented** — already emitted/queryable.
- **Proposed** — valuable, not currently surfaced.

Additionally, each **Proposed** item is tagged as:
- **UX-facing** — required (or strongly justified) to implement one of the pilot Views (A–D) on production surfaces (Tauri IPC + VR shmem).
- **Tooling-only** — useful for debugging, external tooling, and future SSE consumers, but not required to satisfy Views A–D. (Categorized into standard **Logs, Metrics, Traces** telemetry pillars.)

Each item includes a **Transport** annotation and a **Cardinality** for proposed items:
- `per-action`: once per PTT cycle / tool dispatch.
- `high-freq`: >1/sec while active.
- `rare`: on state change only.

### Catalog Overview

| Category | Signal | Status | Audience | Transport |
|---|---|---|---|---|
| **Comms & Radio** | In-game radio messages | Implemented | UX/Tooling | Tauri Event / SSE / REST |
| | Comms snapshot | Implemented | UX/Tooling | Tauri Cmd / SSE |
| | Selected radio/freq/mod/guard | Implemented | UX-facing | Tauri Cmd / SSE |
| | Recipients available | Implemented | UX-facing | Tauri Cmd / SSE |
| | Radio-event metadata | Proposed | Tooling | SSE |
| **PTT** | PTT channel context | Implemented | Tooling | WS |
| | Has listener / can transmit | Proposed | UX-facing | Tauri Event / SSE |
| | Active PTT session lifecycle | Proposed | UX-facing | Tauri Event / SSE |
| **Speech** | Agent transcript stream | Implemented | UX/Tooling | Tauri Event / REST |
| | Local recognition partials | Proposed | UX-facing | Tauri Event / VR |
| | Final recognized sentence | Proposed | UX-facing | Tauri Event / SSE / REST |
| | Detection latency | Proposed | Tooling | SSE / Logs |
| | Grammar/intent set in use | Proposed | Tooling | Tauri Cmd / SSE |
| **Dispatch** | Request/response correlation | Implemented | Tooling | WS / REST |
| | Blocked/gated reason | Implemented | UX/Tooling | WS / REST |
| | Dispatch timeline | Proposed | Tooling | SSE |
| **Health** | Agent connected status | Implemented | UX-facing | Tauri Cmd / Tauri Event / SSE |
| | Fallback engaged | Proposed | UX-facing | Tauri Event / SSE |
| | Agent round-trip / freshness | Proposed | UX-facing | Tauri Cmd / SSE |
| | Audio capture active | Proposed | UX-facing | Tauri Cmd |
| | Audio frame drop rate | Proposed | Tooling | REST |
| | Launcher → Agent audio session connected | Proposed | UX-facing | Tauri Cmd |
| | Source stale/epoch changed | Implemented | Tooling | Tauri Cmd / SSE |
| | Resync required | Implemented | Tooling | SSE |
| | Pipeline drops/queue pressure | Proposed | Tooling | REST |
| **Overlay** | Desktop overlay notifications (toast) | Implemented | UX-facing | Tauri Event |
| | VR overlay widgets | Implemented | UX-facing | VR |
| | VR overlay transport | Implemented | UX-facing | VR |
| | Recognition/dispatch overlays | Proposed | UX-facing | Tauri Event / VR |

### Detailed Catalog

### Comms & Radio
- **In-game radio messages** (**Implemented**) — persisted into the transcript ring buffer and queryable via [Transcripts Response](../../../contracts/transcripts-response.schema.json). Often also emitted as discrete `StreamFrame` `event` payloads (event semantics; schema is [Stream Frame](../../../contracts/stream-frame.schema.json)).
  - Transport: Tauri Event: `transcript-event` | SSE `event` lane | `/v1/transcripts`
- **Comms snapshot** (**Implemented**) — current mission/player/radios/recipients view via [Unified State](../../../contracts/unified-state.schema.json) and (when subscribed) the SSE stream ([Stream Frame](../../../contracts/stream-frame.schema.json)).
  - Transport: Tauri Command: `get_core_state` | SSE `state` lane
- **Selected radio / tuned frequency / modulation / guard** (**Implemented**) — surfaced under comms state in [Unified State](../../../contracts/unified-state.schema.json).
  - Transport: Tauri Command: `get_core_state` | SSE `state` lane
- **Recipients available on current frequency** (**Implemented**) — derived by the Core comms model and surfaced via [Unified State](../../../contracts/unified-state.schema.json).
  - Transport: Tauri Command: `get_core_state` | SSE `state` lane
- **Radio-event metadata** (**Proposed**, **Tooling-only [Logs/Metrics]**, per-action) — structured details for each in-game radio message (sender/recipient callsign, channel, frequency, menu path) as a `StreamFrame` `event` payload with `kind: "radio_message"`. Depends on: event payload typing (P1).
  - Transport: SSE `event` lane (planned)

### PTT & "Who Are We Listening To?"
- **PTT channel context** (**Implemented**, Launcher -> Agent) — start-of-transmit context via [PTT Start](../../../contracts/ptt-start.schema.json) (used to tag audio sessions).
  - Transport: WS (Launcher → Agent)
  - **Known contract drift (current):** Runtime currently includes additional `ptt_start` fields (`session_id`, `ptt_start_ms`) and may send `ptt_channel: null` on some paths, while [PTT Start](../../../contracts/ptt-start.schema.json) currently models only `type` + required `ptt_channel` with `additionalProperties: false`. Treat schema and runtime as temporarily out of sync until reconciled.
- **Has listener / can transmit** (**Proposed**, **UX-facing**, rare) — explicit UI signal explaining why transmit is blocked (e.g., no tuned recipient, radio off, not on ICS). SHOULD reuse [Blocked Reasons](../../../contracts/blocked-reasons.json) where applicable.
  - Transport: Tauri Event | SSE `state` lane (planned)
- **Active PTT session lifecycle** (**Proposed**, **UX-facing**, per-action) — begin/end events with the Vosk `session_id` (see [Session Correlation Model](#session-correlation-model)), channel, and timestamps for UI timers and "recording" indicators. Depends on: session correlation (P0).
  - Transport: Tauri Event | SSE `event` lane (planned)

### Speech Recognition (Local Vosk + Agent)
- **Agent transcript stream** (**Implemented**) — agent-originated partial/final transcripts are persisted into the transcript ring buffer and queryable via [Transcripts Response](../../../contracts/transcripts-response.schema.json).
  - Transport: Tauri Event: `transcript-event` | `/v1/transcripts`
- **Local recognition partials** (**Proposed**, **UX-facing**, high-freq ~5/sec) — continuous partial transcript updates for "what Jarvis is hearing" (useful for VR subtitle widgets). The `SpeechHandle::subscribe_partials()` watch channel already provides latest-value-wins semantics in-process. Do NOT route through the SSE event lane (no coalescing; would saturate slow clients).
  - Transport: Tauri Event: `recognition-partial` | VR `subtitle` widget (short TTL)
  - SSE: **excluded**. If a future debugger needs partials, add a dedicated `GET /v1/stream/partials` endpoint with 200ms coalescing.
- **Final recognized sentence + confidence** (**Proposed**, **UX-facing**, per-action) — recognition result including confidence and selected recipient class. Confidence is currently hardcoded to `1.0` in grammar-mode Vosk; this field becomes meaningful when a statistical LM is added.
  - Transport: Tauri Event | SSE `event` lane `kind: "recognition_final"` (planned) | `/v1/transcripts` (as `local_recognition` category; see [Transcript Extensibility](#transcript-extensibility))
- **Detection latency** (**Proposed**, **Tooling-only [Metrics/Traces]**, per-action) — end-to-end and segment latencies (PTT press → first partial; PTT release → final; final → tool dispatch). Depends on: session correlation (P0).
  - Transport: SSE `event` lane (planned) | debug logging
- **Grammar/intent set in use** (**Proposed**, **Tooling-only [Logs]**, rare) — which recipient class / grammar set was active so the UI can explain recognition behavior.
  - Transport: Tauri Command: `get_core_state` | SSE `state` lane (planned)

### Dispatch / Tool Outcomes
- **Tool request/response correlation** (**Implemented**) — request/response envelopes via [Tool Request](../../../contracts/tool-request.schema.json) and [Tool Response](../../../contracts/tool-response.schema.json) (trace correlation via `traceId`). Note: the local Vosk dispatch path does not currently set `traceId` (see P0).
  - Transport: WS (Core ↔ Agent) | HTTP `POST /v1/command`
- **Blocked/gated execution reason** (**Implemented**) — response can include a reason code from [Blocked Reasons](../../../contracts/blocked-reasons.json).
  - Transport: WS (Core → Agent) | HTTP response
- **Dispatch timeline** (**Proposed**, **Tooling-only [Traces]**, per-action) — structured "recognition → validation → dispatched → completed" timing and outcome events for a per-action activity log. Depends on: session correlation (P0), event payload typing (P1).
  - Transport: SSE `event` lane `kind: "tool_dispatched"` / `kind: "tool_blocked"` (planned)

### Fallback & Agent Health
- **Agent connected status** (**Implemented**) — the Core exposes agent connectivity via [Unified State](../../../contracts/unified-state.schema.json) `status`.
  - Transport: Tauri Command: `get_core_state` | Tauri Event: `agent-status` | SSE `state` lane
- **Fallback engaged** (**Implemented**, **UX-facing**, per-action) — explicit UI signal when the system chooses agent fallback (and why), so the UI can communicate "local recognition failed; escalating to agent".
  - Transport: Tauri Event `ux-event` `kind: "fallback_engaged"` | SSE `event` lane (planned)
- **Ambiguous recipient** (**Implemented**, **UX-facing**, per-action) — dedicated signal when the dispatcher matches a recipient stem but multiple callsigns are on frequency. Surfaces candidate list so the pilot can say the full callsign.
  - Transport: Tauri Event `ux-event` `kind: "ambiguous_recipient"` | SSE `event` lane (planned)
- **Agent round-trip / last transcript time** (**Proposed**, **UX-facing**, rare) — minimal freshness indicators to detect "agent is connected but not responding".
  - Transport: Tauri Command: `get_core_state` | SSE `state` lane (planned)

### Audio Streaming Health
- **Audio capture active** (**Proposed**, **UX-facing**, rare) — boolean indicating whether the microphone capture pipeline is running.
  - Transport: Tauri Command: `get_core_state`
- **Audio frame drop rate** (**Proposed**, **Tooling-only [Metrics]**, rare) — counters for dropped audio frames in the capture/encode pipeline. Debug-only.
  - Transport: `GET /v1/debug/metrics` (pull-only; planned)
- **Launcher → Agent audio session connected** (**Proposed**, **UX-facing**, rare) — boolean indicating whether the Launcher → Agent audio WebSocket (`ws://localhost:8080/audio`) is established.
  - Not currently exposed via `get_core_state` (which only reports Core unified state + Core↔Agent connectivity).
  - Transport: Tauri Command (launcher-owned; planned)

> Audio transport protocol details (binary frames, Opus encoding, session lifecycle) are documented in [Launcher -> Agent Audio](../../ipc/launcher-agent-audio.md).

### System Health / Data Freshness
- **Source stale/connected/epoch changed** (**Implemented**) — surfaced as `StreamFrame` `status` frames ([Stream Frame](../../../contracts/stream-frame.schema.json)) and via status in [Unified State](../../../contracts/unified-state.schema.json).
  - Transport: Tauri Command: `get_core_state` | SSE `status` lane
- **Resync required** (**Implemented**) — `StreamFrame` `status` frame `resync_required` indicates the client should refresh state via `GET /v1/state`.
  - Transport: SSE `status` lane
- **Pipeline drops / queue pressure** (**Proposed**, **Tooling-only [Metrics]**, rare) — counters for dropped audio frames, missed polling, buffer overruns (debug UI and "why did it miss my command?" explanations).
  - Transport: `GET /v1/debug/metrics` (pull-only; planned)

### Overlay / VR Presentation
- **Desktop overlay notifications (toast)** (**Implemented**) — lightweight launcher notifications (not `OverlayPayload`).
  - Transport: Tauri Event: `overlay-trigger`
- **VR overlay widgets** (**Implemented**) — canonical payload for `subtitle`, `comms_card`, `checklist` via [Overlay Payload](../../../contracts/overlay-payload.schema.json).
  - Transport: VR shmem widget slot
- **VR overlay transport** (**Implemented**) — shared memory layout and atlas described by [VR Overlay Shared Memory](../../../contracts/vr-overlay-shmem.schema.json) and [VR Overlay Shared Memory](../../ipc/vr-overlay-shmem.md).
  - Transport: VR shmem
- **Recognition/dispatch overlays** (**Proposed**, **UX-facing**, per-action) — reuse existing overlay kinds: `subtitle` for recognition state ("Listening...", "Recognized: request refuel"), `comms_card` for dispatch status (`executed`/`blocked`). Do NOT add new `OverlayPayload` enum variants — the existing kinds match the visual presentation; new variants would force match-arm updates across all consumers for zero UX differentiation. If kind-distinct VR rendering is needed later, add a `style_hint` field to `subtitle` instead.
  - Transport: Tauri Event: `overlay-trigger` | VR shmem `subtitle`/`comms_card` widget

## Transcript Extensibility

The transcript ring buffer (`TranscriptBuffer`, capacity 500) currently has two categories (`in_game`, `agent`) and fields `text`, `speaker`, `category`, `timestamp`, `is_final`.

**Resolution (P2):** Extend with a third category and optional fields:

- New category: `local_recognition` — pushed on Vosk final result with matched intent.
- New optional fields: `confidence` (`f32`; `1.0` in grammar mode — document this so consumers don't treat it as real confidence), `recipient_class` (`String`), `session_id` (`String`, from the Vosk session UUID), `intent_id` (`String`).

Schema impact: extend `category` enum in [transcripts-response.schema.json](../../../contracts/transcripts-response.schema.json); add optional fields. Backward-compatible (new fields are optional, existing consumers ignore them). Memory impact: ~40 bytes/entry x 500 = ~20KB. Depends on: session correlation (P0).

## Channel Assignment Rules

When adding new UI-facing observability, these rules SHOULD be followed. When the first external SSE consumer is deployed, this section becomes normative and requires an ADR amendment for exceptions.

| Signal type | Tauri IPC | SSE lane | VR shmem | REST |
|---|---|---|---|---|
| Discrete per-action events (recognition final, tool dispatched, blocked) | Tauri Event | `event` lane | N/A | N/A |
| Continuously-true state (active recipient class, is_listening, session id) | Tauri Command: `get_core_state` | `state` lane | N/A | N/A |
| Durable history (transcripts, post-mission review) | Tauri Event: `transcript-event` | N/A | N/A | `/v1/transcripts` |
| High-frequency partials (>1/sec) | Tauri Event (watch channel) | **Excluded** | `subtitle` widget (short TTL) | N/A |
| Debug metrics (counters, latencies) | N/A | N/A | N/A | `GET /v1/debug/metrics` (pull) |
| VR pilot feedback | N/A | N/A | Reuse existing widget kinds | N/A |

**Key constraints:**
- **VR shmem:** 32-slot hard ceiling. Proposed widgets MUST be transient (short TTL, auto-dismissed by `VrBridge.tick()`). Do not add permanent widget kinds without zone budget analysis.
- **SSE event lane:** No coalescing. Do NOT route high-frequency signals (>1/sec) through this lane. If a future debugger needs high-frequency streams, use a dedicated SSE endpoint with explicit coalescing (e.g., `GET /v1/stream/partials` at 200ms).
- **Tauri IPC:** Primary production surface. All user-visible signals MUST be available via Tauri IPC, even if also available via SSE.

Keep schemas contract-first: add or extend JSON schemas in `contracts/`, then update these docs to describe semantics and sequencing.

## Roadmap

Ordered by dependency graph and risk/reward. The full phased implementation plan is in [implementation-plan.md](implementation-plan.md).

| Priority | Status | Item | Type | Description | Depends on |
|---|---|---|---|---|---|
| **P0** | To Do | Session correlation | Code (4-5 files) | Thread Vosk `session_id` as `traceId` through `RecognitionResult` -> `dispatch_tool_request()` -> `ToolRequest` -> `ToolResponse` -> `OverlayPayload`. No schema changes. | -- |
| **P1** | To Do | Event `kind` discriminator | Schema + code | Add `kind` field to `eventFrame.payload` in `stream-frame.schema.json`. Update `emit_event()` in `stream.rs` to require `kind`. Zero SSE consumers today = zero breakage. | -- |
| **P1** | To Do | PTT start contract reconciliation | Schema + code | Reconcile [PTT Start](../../../contracts/ptt-start.schema.json) with runtime `ptt_start` payload shape (currently includes `session_id`, `ptt_start_ms`, and nullable `ptt_channel` on some paths). Align schema and producer/consumer validation semantics. | -- |
| **P2** | To Do | PTT lifecycle emits | Code | Emit begin/end PTT session events (with Vosk `session_id`, channel, timestamps) via Tauri IPC for View A timers and "recording" indicators. | P0 |
| **P2** | To Do | Per-action UX events | Code | Emit per-action events via Tauri IPC for: `recognition_final`, `fallback_engaged`, `tool_dispatched`, `tool_blocked`, `tool_completed` (naming TBD). These back View A/C without relying on SSE. | P0 |
| **P2** | To Do | Transcript extensibility | Schema + code | Add `local_recognition` category, optional `confidence`/`recipient_class`/`session_id`/`intent_id` fields to `TranscriptEntry` and schema. | P0 |
| **P2** | To Do | Partials wiring | Code | Bridge `SpeechHandle::subscribe_partials()` -> Tauri Event: `recognition-partial` in PTT event loop (generalize from test_recognition command). | -- |
| **P3** | To Do | Audio health signals | Doc + code | Add `audio_capture_active` to state; add `/v1/debug/metrics` endpoint. | -- |
| **P3** | To Do | Normative channel rules | Doc (ADR) | Promote channel assignment rules to MUST when first SSE consumer is deployed. | P1 |
