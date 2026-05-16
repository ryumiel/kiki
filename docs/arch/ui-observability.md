# UI Observability and Pilot Feedback

## Overview

Kiki exposes pilot-facing feedback through three coordinated surfaces:

- the desktop launcher in `desktop/`
- the VR overlay pipeline documented in [../ipc/vr-overlay-shmem.md](../ipc/vr-overlay-shmem.md)
- external debugging and tooling surfaces on the HTTP/SSE API

This document is the owning cross-module note for the signal model behind those surfaces. It
describes what the UI consumes, how signals are grouped, and which contracts and transports are
canonical. Module-local UI behavior stays in [../../desktop/README.md](../../desktop/README.md),
while lower-level runtime details stay in [audio-and-ptt.md](audio-and-ptt.md),
[vr-system.md](vr-system.md), and the module docs under `crates/`.

## Pilot-Facing Surfaces

The current launcher and VR feedback model centers on these user-facing surfaces:

- **Launch Readiness / System Health**: pre-flight confirmation that telemetry, audio, agent, and
  VR surfaces are healthy before the pilot enters the headset.
- **Voice HUD**: live PTT state, recognition partials, final recognition results, and fallback
  status.
- **Radio Panel and transcript stream**: current radio state, recipients, and comms history.
- **Action Feedback and Session Timeline**: end-to-end correlation from recognition to dispatch,
  completion, blocking, and related historical events.
- **Callability**: which intents are currently callable, blocked, or cooling down.

The current desktop view layout and ownership boundaries are documented in
[../../desktop/README.md](../../desktop/README.md).

## State Ownership Model

UI state is intentionally split into three categories:

| Category | Examples | Ownership |
|----------|----------|-----------|
| Server-authoritative snapshots | unified world state, process status, audio health, VR health | Core/runtime data exposed through typed Tauri commands and runtime-backed APIs |
| Session event streams | `voice-session`, `action-outcome`, warning `ux-event`, transcript updates, agent status | Runtime and desktop event emitters |
| Local UI state | active tab, drawers, modals, draft form state, copy feedback | Frontend-only state in React/stores |

This split matches the launcher store structure under `desktop/src/stores/`:

- `useWorldStore` for server state
- `useSessionStore` for live session events
- `useUiStore` for purely local UI state

## Transport Surfaces

### Tauri IPC

Tauri IPC is the primary production surface for the desktop launcher.

- Commands provide current snapshots and operator actions through the typed API wrappers under
  `desktop/src/core/`.
- Event channels provide live feedback without requiring the frontend to own backend state.

Current feedback/event channels include:

- `voice-session` for PTT begin/end, recognition partials/finals, fallback, and ambiguous-recipient events
- `action-outcome` for traced tool dispatch, blocking, and completion outcomes
- `ux-event` for warning/system feedback that still does not belong on the session streams, including `audio_backpressure` and `audio_capture_failed`
- `transcript-event`, `agent-status`, and `overlay-trigger` for existing transcript, agent, and
  desktop notification flows
- `world-model-changed` for full unified world-state replacement on any revision delta
- `connectivity-changed`, `comms-changed`, and `flight-context-changed` for change-detected slices
  of the world model — emitted alongside `world-model-changed` so consumers can subscribe to
  focused payloads without the full-world churn (see
  [../adr/adr-020-contract-source-of-truth.md](../adr/adr-020-contract-source-of-truth.md) and
  the payload definitions in `crates/kiki-desktop/src/events.rs`)

These channels are fire-and-forget. A closed or backgrounded desktop window must not back-pressure
runtime execution.

### HTTP + SSE

The HTTP/SSE surface on port `7201` exists for external tooling and debugging, not as the primary
desktop UI transport.

- `GET /v1/state` exposes the unified snapshot surface.
- `GET /v1/stream` exposes streaming lanes for telemetry, state, event, and status updates.
- `GET /v1/transcripts` exposes transcript history.

The desktop launcher should not depend on SSE for its normal in-process feedback loop.

### VR Shared Memory

The VR overlay path is a separate visual feedback surface.

- Desktop/runtime code produces `OverlayPayload` updates.
- `kiki-vr` renders atlas/layout data and publishes it to shared memory.
- the OpenXR layer consumes that shared memory and injects HUD widgets into the DCS frame loop.

This path carries visual overlay widgets only. See [../ipc/vr-overlay-shmem.md](../ipc/vr-overlay-shmem.md)
and [vr-system.md](vr-system.md).

## Correlation Model

PTT-driven interactions use a shared correlation chain across recognition, execution, and
feedback:

- a recognition session starts with a Vosk `session_id`
- the local execution path maps that session to `trace_id` for tool request/response and overlay
  correlation
- desktop views use `session_id` and `trace_id` to join Voice HUD, Action Feedback, Session
  Timeline, and overlay-related outcomes

Externally submitted tool requests can continue to supply their own `trace_id` values; they do not
need to share the Vosk session identifier.

## Canonical Contracts

Field-level schema ownership stays in `contracts/`:

- [../../contracts/ui-event-voice-session.schema.json](../../contracts/ui-event-voice-session.schema.json)
- [../../contracts/ui-event-action-outcome.schema.json](../../contracts/ui-event-action-outcome.schema.json)
- [../../contracts/ui-event-ux.schema.json](../../contracts/ui-event-ux.schema.json)
- [../../contracts/unified-state.schema.json](../../contracts/unified-state.schema.json)
- [../../contracts/stream-frame.schema.json](../../contracts/stream-frame.schema.json)
- [../../contracts/overlay-payload.schema.json](../../contracts/overlay-payload.schema.json)

Transport narratives that complement those contracts:

- [../ipc/core-rio.md](../ipc/core-rio.md)
- [../ipc/desktop-rio-audio.md](../ipc/desktop-rio-audio.md)
- [../ipc/vr-overlay-shmem.md](../ipc/vr-overlay-shmem.md)

## Related Owning Docs

- [../../desktop/README.md](../../desktop/README.md) — launcher surfaces and current UI model
- [audio-and-ptt.md](audio-and-ptt.md) — audio, PTT, and speech runtime behavior
- [vr-system.md](vr-system.md) — VR overlay runtime, preview flow, and shared-memory behavior
- [../../crates/kiki-desktop/src/README.md](../../crates/kiki-desktop/src/README.md) — desktop backend commands, event sink, and runtime wiring
