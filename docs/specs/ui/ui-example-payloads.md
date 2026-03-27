# UI Example Payloads

> Status: active spec
> Scope: representative examples of the data shapes the UI consumes

This document provides concrete examples of the most important payloads and snapshots used by Kiki UI. The goal is to make the UI spec readable without forcing every reader to infer example objects from the schemas.

These examples are representative rather than exhaustive. The schemas in `contracts/` remain authoritative.

## Unified State Snapshot Example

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
    "mission": {
      "title": "Case I Recovery",
      "theatre": "Persian Gulf",
      "multiplayer": false
    },
    "player": {
      "callsign": "Ghost 201",
      "coalition": "blue",
      "airborne": true
    },
    "radios": [
      {
        "name": "UHF 1",
        "frequencyMhz": 251.0,
        "modulation": "AM",
        "guard": true,
        "intercom": false,
        "device_id": 1
      }
    ],
    "recipients": {
      "atc": [
        {
          "id_": 41,
          "callsign": "Marshal",
          "type": "ATC",
          "freq": 251.0
        }
      ]
    }
  },
  "audio": {
    "capture_active": true,
    "device_name": "Microphone (USB Audio Device)",
    "rms_level": 0.23,
    "ptt_active": false,
    "dropped_spsc_samples": 0,
    "dropped_drain_chunks": 0,
    "dropped_drain_chunks_16k": 0,
    "error_flag": false,
    "last_error": null,
    "mixer_error_flag": false,
    "mixer_last_error": null
  },
  "controls": {
    "weight_on_wheels": false,
    "hook_down": false,
    "speedbrake_normalized": 0.0
  },
  "power_state": "powered"
}
```

Primary desktop consumers:

- Preflight Check
- Mission Feed
- Telemetry panel
- Radio panel

## Recognition Partial Example

```json
{
  "kind": "recognition_partial",
  "observedAt": "2026-03-26T16:12:09Z",
  "sessionId": "vosk-8fb13d6f",
  "text": "marshal ghost two zero one"
}
```

Primary consumers:

- Mission Feed
- test-recognition tooling

## PTT Session Begin Example

```json
{
  "kind": "ptt_session_begin",
  "observedAt": "2026-03-26T16:12:08Z",
  "sessionId": "vosk-8fb13d6f",
  "channel": "TX1",
  "pttStartMs": 9823314
}
```

## PTT Session End Example

```json
{
  "kind": "ptt_session_end",
  "observedAt": "2026-03-26T16:12:11Z",
  "sessionId": "vosk-8fb13d6f",
  "channel": "TX1",
  "pttEndMs": 9826220,
  "timedOut": false,
  "droppedChunks": 0,
  "dropped16kChunks": 0,
  "releaseToCompletionMs": 128,
  "latencyBudgetExceeded": false
}
```

Primary consumers:

- Mission Feed
- debug/performance interpretation

## UX Event Examples

### Recognition Final

```json
{
  "kind": "recognition_final",
  "observedAt": "2026-03-26T16:12:11Z",
  "sessionId": "vosk-8fb13d6f",
  "rawTranscript": "marshal ghost two zero one commencing",
  "recipientClass": "atc",
  "intentId": "atc.commence"
}
```

### Fallback Engaged

```json
{
  "kind": "fallback_engaged",
  "observedAt": "2026-03-26T16:12:11Z",
  "sessionId": "vosk-8fb13d6f",
  "recipientClass": "atc",
  "reason": "no_intent_match"
}
```

### Ambiguous Recipient

```json
{
  "kind": "ambiguous_recipient",
  "observedAt": "2026-03-26T16:12:11Z",
  "sessionId": "vosk-8fb13d6f",
  "recipientClass": "flight",
  "candidates": ["Ghost 201", "Ghost 202"]
}
```

### Tool Dispatched

```json
{
  "kind": "tool_dispatched",
  "observedAt": "2026-03-26T16:12:11Z",
  "traceId": "trace-2ec0a1a3",
  "intentId": "atc.commence"
}
```

### Tool Blocked

```json
{
  "kind": "tool_blocked",
  "observedAt": "2026-03-26T16:12:11Z",
  "traceId": "trace-2ec0a1a3",
  "intentId": "atc.commence",
  "blockedReason": "recipient_not_available"
}
```

### Tool Completed

```json
{
  "kind": "tool_completed",
  "observedAt": "2026-03-26T16:12:11Z",
  "traceId": "trace-2ec0a1a3",
  "intentId": "atc.commence"
}
```

### Audio Backpressure

```json
{
  "kind": "audio_backpressure",
  "observedAt": "2026-03-26T16:12:09Z",
  "sessionId": "vosk-8fb13d6f",
  "deltaDroppedChunks": 3,
  "deltaDropped16kChunks": 2,
  "deltaDroppedMs": 40,
  "cumulativeDroppedChunks": 6,
  "cumulativeDropped16kChunks": 4
}
```

Primary consumers:

- Mission Feed

## Overlay Payload Examples

### Subtitle

```json
{
  "version": "1.0.0",
  "kind": "subtitle",
  "text": "Marshal: commence, expected platform 180",
  "severity": "info",
  "traceId": "trace-2ec0a1a3"
}
```

### Subtitle Warning Variant

```json
{
  "version": "1.0.0",
  "kind": "subtitle",
  "text": "Warning: audio loss detected",
  "severity": "warning"
}
```

### Comms Card

```json
{
  "version": "1.0.0",
  "kind": "comms_card",
  "recipient": "Marshal",
  "intent": "atc.commence",
  "status": "executed",
  "correctedLine": "Marshal, Ghost 201, commencing",
  "traceId": "trace-2ec0a1a3"
}
```

### Blocked Comms Card

```json
{
  "version": "1.0.0",
  "kind": "comms_card",
  "recipient": "Texaco",
  "intent": "tanker.ready_precontact",
  "status": "blocked",
  "blockedReason": "recipient_not_on_selected_radio",
  "suggestions": ["Select UHF 2", "Use intended tanker frequency"],
  "traceId": "trace-6d7e0014"
}
```

### Checklist

```json
{
  "version": "1.0.0",
  "kind": "checklist",
  "title": "Case I Recovery",
  "status": "active",
  "currentStep": "Switch to Marshal on 251.000",
  "nextStep": "Report angels and state",
  "traceId": "trace-9f4cb1e2"
}
```

## VR Settings Example

```json
{
  "safe_zone_deg": 5.0,
  "cylinder_radius_m": 1.5,
  "cylinder_vertical_offset_m": 0.0,
  "theme_preset": "dark",
  "style_overrides": {
    "subtitle_font_size": null,
    "comms_font_size": null,
    "checklist_font_size": null,
    "padding_px": null,
    "bg_color": null,
    "text_color": null,
    "border_color": null,
    "opacity": null
  },
  "subtitle": {
    "enabled": true,
    "anchor": "bottom-center",
    "max_stack": 1,
    "dismiss_ms": 5000,
    "width_m": 1.05,
    "depth_m": 0.2,
    "slice_count": 8
  },
  "comms_card": {
    "enabled": true,
    "anchor": "bottom-left",
    "max_stack": 2,
    "dismiss_ms": 8000,
    "width_m": 0.95,
    "depth_m": 0.34,
    "slice_count": 8
  },
  "checklist": {
    "enabled": true,
    "anchor": "middle-right",
    "max_stack": 1,
    "dismiss_ms": 0,
    "width_m": 0.95,
    "depth_m": 0.36,
    "slice_count": 8
  },
  "dnd_phases": ["Approach", "Landing"],
  "earcons": { "enabled": true, "volume": 1.0 },
  "accessibility": { "shape_coding": false, "font_size_preset": "readable" }
}
```

## Radio Message Event Example

```json
{
  "kind": "radio_message_received",
  "observedAt": "2026-03-26T16:12:14Z",
  "text": "Ghost 201, Marshal, expected platform heading 180, report angels",
  "sender": { "id": 41, "callsign": "Marshal" },
  "receiver": { "id": 16777472, "callsign": "Ghost 201" },
  "eventId": "msg_41_16777472_0012",
  "eventKey": "atc.platform"
}
```

Primary consumers: Mission Feed

## Mission Feed Exchange Example

Sequence of events in a typical Mission Feed exchange:

1. PTT Session Begin:
   ```json
   {"kind": "ptt_session_begin", "sessionId": "vosk-8fb13d6f", "channel": "TX1", "pttStartMs": 9823314}
   ```

2. Recognition Partial:
   ```json
   {"kind": "recognition_partial", "sessionId": "vosk-8fb13d6f", "text": "marshal ghost two zero one"}
   ```

3. PTT Session End:
   ```json
   {"kind": "ptt_session_end", "sessionId": "vosk-8fb13d6f", "channel": "TX1", "pttEndMs": 9826220}
   ```

4. Pilot transcript:
   ```json
   {"speaker": "Pilot", "text": "Marshal, Ghost 201, commencing", "isFinal": true}
   ```

5. Recognition Final:
   ```json
   {"kind": "recognition_final", "sessionId": "vosk-8fb13d6f", "rawTranscript": "marshal ghost two zero one commencing", "recipientClass": "atc", "intentId": "atc.commence"}
   ```

6. Tool Dispatched:
   ```json
   {"kind": "tool_dispatched", "traceId": "trace-2ec0a1a3", "intentId": "atc.commence"}
   ```

7. Tool Completed:
   ```json
   {"kind": "tool_completed", "traceId": "trace-2ec0a1a3", "intentId": "atc.commence"}
   ```

8. Kiki transcript:
   ```json
   {"speaker": "Kiki", "text": "Marshal, Ghost 201, commencing approach", "isFinal": true}
   ```

9. Radio message (DCS response):
   ```json
   {"kind": "radio_message_received", "text": "Ghost 201, Marshal, expected platform heading 180, report angels", "sender": {"callsign": "Marshal"}, "receiver": {"callsign": "Ghost 201"}}
   ```

Note: In the Mission Feed conversation zone, entries 4, 8, and 9 are visible as the primary conversation. Entries 5, 6, 7 appear in the event gutter. Entry 2 appears as live partial text during PTT. Entries 1 and 3 are PTT lifecycle events visible in the gutter.

## Canonical References

- `../../../contracts/unified-state.schema.json`
- `../../../contracts/ui-event-recognition-partial.schema.json`
- `../../../contracts/ui-event-ptt-session.schema.json`
- `../../../contracts/ui-event-ux.schema.json`
- `../../../contracts/overlay-payload.schema.json`
- `../../../desktop/src/components/settings/VrOverlaySettings.tsx`
