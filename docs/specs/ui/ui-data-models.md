# UI Data Models

> Status: active spec
> Scope: UI-relevant state and event models, example fields, ownership, and consumers

This document describes the data models that matter directly to Kiki UI. It is intended to be useful to design, implementation, and test fixture creation.

It does not replace the authoritative schemas in `contracts/`. Instead, it explains how the UI should think about those models.

## Model Categories

The UI consumes five broad families of models:

1. world snapshot state
2. session event streams
3. process and health models
4. configuration models
5. VR overlay models

## 1. Unified State Snapshot

- Model name: `UnifiedState`
- Ownership: runtime/Core authoritative snapshot
- Canonical schema: `../../../contracts/unified-state.schema.json`
- Primary desktop consumers:
  - Preflight Check
  - Mission Feed
  - Telemetry panel
  - Radio panel
- Primary contents used by UI:
  - `version`
  - `revision`
  - `status`
  - `snapshot`
  - `comms`
  - `audio`
  - `controls`
  - `power_state`

### Important Fields

`status`

- source connection states for DCS-BIOS, VAICOM, DCS Lua, and Rio

`snapshot`

- flight phase and kinematics, used by dashboard-like surfaces

`comms`

- mission title, theatre, player data, radio list, recipient roster

`audio`

- capture state, RMS level, dropped-chunk counters, error flags

`controls`

- gear, flaps, hook, speedbrake, spoilers, wing sweep emergency, weight on wheels

### Example Shape

```json
{
  "version": "2.0.0",
  "revision": 142,
  "status": {
    "dcsBios": { "connected": true, "stale": false, "epoch": 12 },
    "vaicomState": { "connected": true, "stale": false, "epoch": 7 },
    "vaicomEvents": { "connected": true, "stale": false, "epoch": 7 },
    "dcsLua": { "connected": true, "stale": false, "epoch": 12 },
    "rio": { "connected": true, "stale": false, "epoch": 18 }
  },
  "snapshot": {
    "phase": "Approach",
    "phase_confidence": 0.92,
    "kinematics": {
      "ias_kts": 154.0,
      "altitude_ft": 1820.0,
      "radar_alt_ft": 720.0
    }
  },
  "comms": {
    "mission": { "title": "Case I Recovery", "theatre": "Persian Gulf", "multiplayer": false },
    "player": { "callsign": "Ghost 201", "coalition": "blue", "airborne": true },
    "radios": [
      { "name": "UHF 1", "frequencyMhz": 251.0, "modulation": "AM", "guard": true, "intercom": false, "device_id": 1 }
    ],
    "recipients": {
      "atc": [
        { "id_": 41, "callsign": "Marshal", "freq": 251.0, "type": "ATC" }
      ]
    }
  }
}
```

### UI Interpretation Notes

- `UnifiedState` is authoritative when present
- nullable fields should not be treated as an error by themselves
- revision ordering matters for merge behavior in the frontend

## 2. Recognition Partial Event

- Model name: `UiEventRecognitionPartial`
- Ownership: runtime session event stream
- Canonical schema: `../../../contracts/ui-event-recognition-partial.schema.json`
- Primary consumers:
  - Mission Feed (live partial text and derived display behavior)
  - test-recognition flows in developer tooling

### Key Fields

- `kind = recognition_partial`
- `observedAt`
- `sessionId`
- `text`

### UI Interpretation Notes

- this event is high-frequency
- it represents unstable text-in-progress rather than final meaning
- desktop stores keep only the latest `partialText` for the main live UI

## 3. PTT Session Event

- Model name: `UiEventPttSession`
- Ownership: runtime session event stream
- Canonical schema: `../../../contracts/ui-event-ptt-session.schema.json`
- Primary consumers:
  - Mission Feed
  - shared footer status behavior

### Key Fields

Begin event:

- `kind = ptt_session_begin`
- `sessionId`
- `channel`
- `pttStartMs`

End event:

- `kind = ptt_session_end`
- `sessionId`
- `channel`
- `pttEndMs`
- `timedOut`
- optional dropped-chunk and latency metrics

### UI Interpretation Notes

- begin/end events define the active session for the Mission Feed
- latency and dropped-audio fields are important for debug and performance surfaces
- not every screen needs to render every field

## 4. UX Event Stream

- Model name: `UiEventUx`
- Ownership: runtime session event stream
- Canonical schema: `../../../contracts/ui-event-ux.schema.json`
- Primary consumers:
  - Mission Feed

### Event Kinds

- `recognition_final`
- `fallback_engaged`
- `ambiguous_recipient`
- `tool_dispatched`
- `tool_blocked`
- `tool_completed`
- `audio_backpressure`

### Important Field Patterns

Recognition final:

- `sessionId`
- `rawTranscript`
- `recipientClass`
- `intentId` optional or null

Fallback engaged:

- `sessionId`
- `recipientClass`
- `reason`

Ambiguous recipient:

- `sessionId`
- `recipientClass`
- `candidates[]`

Tool lifecycle:

- `traceId`
- `intentId`
- `blockedReason` where relevant

Audio backpressure:

- session id
- dropped chunk counts
- dropped milliseconds

### UI Interpretation Notes

- not all UX events have `traceId`
- `intentId` may be null on `recognition_final`
- `blockedReason` is only valid on blocked lifecycle events

## 5. Transcript / Log Message Model

- Model name: desktop transcript/log message shape
- Ownership: desktop session store
- Canonical implementation source: `../../../desktop/src/lib/transcript-dedup.ts` and `../../../desktop/src/stores/sessionStore.ts`
- Primary consumers:
  - Mission Feed
  - some failure/status feedback paths

### Typical Fields

- `id`
- `timestamp`
- `speaker`
- `text`
- `isFinal`
- `isStatus` optional

### UI Interpretation Notes

- transcript events are normalized into display-ready log entries
- status entries like `Listening...` and `Thinking...` are not the same as final transcript lines

## 6. Process Status Model

- Model name: desktop process status list
- Ownership: desktop backend/runtime integration
- Canonical implementation source: `processApi` and `worldStore`
- Primary consumers:
  - Preflight Check

### UI Interpretation Notes

- process state is user-visible and can include failures with explicit text
- Core service may be represented differently than external managed processes because it is in-process

## 7. Audio Health Model

- Model name: audio health payload
- Ownership: runtime audio subsystem
- Primary consumers:
  - Preflight Check
  - Audio settings UI
  - performance/debug surfaces

### Important Fields Used By UI

- `capture_active`
- `device_name`
- `rms_level`
- `ptt_active`
- dropped chunk counts
- error flags and last error strings

### UI Interpretation Notes

- capture active with zero RMS is a distinct and important degraded state
- dropped chunks are meaningful for both readiness and post-event diagnosis

## 8. Local UI State Model

- Model name: frontend-only UI state
- Ownership: `uiStore`
- Primary consumers:
  - shell and navigation
  - telemetry modal
  - copy feedback
  - dev PTT toggles
  - settings scroll targeting

### Important Fields

- `primaryView` — the active top-level view (Preflight, Mission Feed, Settings)
- `activeAuxPanel` — the currently open auxiliary panel, if any (Radio, Callability, Telemetry, Intent Lab); null when no panel is open
- `loading`
- `appVersion`
- `appMode`
- `stateViewerOpen`
- `stateViewerData`
- `copyFeedback`
- `devPttOverrides`
- `settingsScrollTarget`

### UI Interpretation Notes

- this state is not authoritative product data
- it still matters to the user experience and must be documented so shell and modals behave consistently
- auxiliary panel state is independent of primary view navigation; toggling a panel does not change the primary view

## 9. VR Settings Model

- Model name: `VrSettings`
- Ownership: desktop settings persistence plus VR runtime consumer
- Primary consumers:
  - VR settings editor
  - live preview
  - VR runtime bridge

### Important Fields

- `safe_zone_deg`
- `cylinder_radius_m`
- `cylinder_vertical_offset_m`
- `theme_preset`
- `style_overrides`
- `subtitle`, `comms_card`, `checklist` widget configs
- `dnd_phases`
- `earcons`
- `accessibility`

### UI Interpretation Notes

- built-in profiles change layout density and widget behavior without erasing all aesthetic choices
- the desktop VR settings editor is the main authoring tool for this model

## 10. Overlay Payload Model

- Model name: `OverlayPayload`
- Ownership: runtime overlay producer
- Canonical schema: `../../../contracts/overlay-payload.schema.json`
- Primary consumers:
  - VR runtime
  - desktop preview consumer

### Variants

- subtitle
- comms_card
- checklist

### UI Interpretation Notes

- overlay payloads are runtime-facing, not shell-facing
- VR consumers should treat these as visual widget instructions, not generic message logs

## 11. Radio Message Event

- Model name: `RadioMessageReceived`
- Ownership: runtime event stream (VAICOM integration)
- Transport: `radio-message-received` Tauri IPC channel (NEW)
- Primary consumers:
  - Mission Feed (radio traffic stream)

### Key Fields

- `text` — the spoken radio message content
- `sender` — sender entity (callsign or unit ID)
- `receiver` — receiver entity (callsign or unit ID)
- `eventId` — VAICOM event identifier
- `eventKey` — VAICOM event key
- `timestamp` — when the message was received

### Source Path

VAICOM PRO sends radio events via UDP. The runtime `vaicom_task` processes these and forwards structured `RadioEvent` data through the `RuntimeEventBus` to the Tauri IPC layer.

### UI Interpretation Notes

- Radio messages are DCS simulation traffic, not user-generated
- Sender IDs may be numeric unit IDs that need resolution to callsigns via the `comms.recipients` map
- Volume can be bursty during active comms (approach, landing, combat)
- These events are distinct from the pilot's own voice commands

## Consumption Summary

| Model | Main consumers |
| --- | --- |
| UnifiedState | Preflight Check, Mission Feed, Telemetry panel, Radio panel |
| Recognition partial | Mission Feed, test tools |
| PTT session event | Mission Feed, status surfaces |
| UX event stream | Mission Feed |
| Transcript/log messages | Mission Feed |
| Radio message event | Mission Feed |
| Process status | Preflight Check |
| Audio health | Preflight Check, Audio settings |
| Local UI state | shell, modal, dev controls |
| VrSettings | VR settings editor, preview, runtime |
| OverlayPayload | VR widgets and preview |

## Canonical References

- `../../../contracts/unified-state.schema.json`
- `../../../contracts/ui-event-recognition-partial.schema.json`
- `../../../contracts/ui-event-ptt-session.schema.json`
- `../../../contracts/ui-event-ux.schema.json`
- `../../../contracts/overlay-payload.schema.json`
- `../../../desktop/src/stores/worldStore.ts`
- `../../../desktop/src/stores/sessionStore.ts`
- `../../../desktop/src/stores/uiStore.ts`
- `../../../desktop/src/types/ux-events.ts`
