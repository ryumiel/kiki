# Launcher -> Agent Audio Streaming

## Purpose

The Launcher streams PTT-gated audio from the pilot's microphone to the Agent Service for voice recognition. Each audio message includes channel context (radio, frequency, recipient) so the AI can tailor its responses to the communication context.

This is a **separate WebSocket pathway** from the Core-Agent IPC (port 7200). The Launcher connects directly to the Agent Service's audio server.

## Transport

| Parameter | Value |
|-----------|-------|
| Protocol | WebSocket (JSON) |
| Endpoint | `ws://localhost:8080/audio` |
| Direction | Launcher → Agent Service |
| Trigger | PTT joystick button press |

## Message Format

### AudioMessage (Launcher → Agent)

```json
{
  "audio_chunk": [0, 128, -64, ...],
  "context": null,
  "ptt_channel": {
    "channel": "Radio1",
    "radio_name": "UHF",
    "frequency_mhz": 265.0,
    "recipient": "Texaco",
    "recipient_type": "Radio"
  },
  "timestamp_ms": 1707400000000
}
```

| Field | Type | Description |
|-------|------|-------------|
| `audio_chunk` | `i16[]` | PCM16 mono samples at 24kHz |
| `context` | `ContextSnapshot?` | DCS telemetry snapshot (flight phase, kinematics) |
| `ptt_channel` | `PttChannelContext?` | Resolved channel with radio/frequency/recipient |
| `timestamp_ms` | `u64` | Unix timestamp in milliseconds |
| `is_last` | `boolean` | `true` on PTT release (final message in stream). Defaults to `false` for backward compatibility. Always sent, even with an empty `audio_chunk`. |

### PttChannelContext

| Field | Type | Description |
|-------|------|-------------|
| `channel` | `PttChannel` | Enum: `Radio1`, `Radio2`, `Ics`, `JarvisDirect`, `ReservedMp` |
| `radio_name` | `string?` | Radio name (e.g., "UHF", "VHF/AM") — null for ICS/JarvisDirect |
| `frequency_mhz` | `f64?` | Tuned frequency in MHz — null for ICS/JarvisDirect |
| `recipient` | `string?` | Resolved recipient (e.g., "Texaco", "Jester") — null if unknown |
| `recipient_type` | `RecipientType` | Enum: `Radio`, `Ics`, `JarvisDirect`, `ReservedMp` |

## Sequences

### PTT Press → Audio Stream

```
Joystick ──button press──► PttHandler ──PttEvent::Pressed(channel)──► PTT Event Loop
                                                                         │
                                                                    resolve channel
                                                                    context (VAICOM)
                                                                         │
                                                                    has_listener()?
                                                                    ┌────┴────┐
                                                                   YES       NO
                                                                    │         │
                                                              start stream   emit overlay
                                                              via BridgeClient  "No listener"
                                                                    │
                                                              ┌─────┴──────┐
                                                              │ AudioMessage │──JSON WS──► Agent Service
                                                              │ + channel   │             (port 8080)
                                                              │   context   │
                                                              └────────────┘
```

### Channel-Aware AI Prompting

The Agent Service uses `PttChannelContext` to build a system prompt for the AI:

| Channel Type | AI Behavior |
|-------------|-------------|
| `Radio` (with recipient) | Respond as the addressed station (e.g., Texaco tanker) |
| `Ics` | Internal crew communication, casual tone |
| `JarvisDirect` | Direct interaction with Jarvis AI assistant |
| `ReservedMp` | Do not respond (player-to-player) |

## Invariants

- **No-Listener Gating**: If `has_listener()` returns false for the resolved channel, audio is NOT streamed. An overlay notification is shown instead.
- **Lazy Connection**: The Launcher attempts connection to the Agent audio server on first PTT press if not already connected.
- **First-Press-Wins**: Only one PTT channel can be active at a time. If a button is already held, subsequent presses are ignored.
- **Pre-roll**: Audio capture runs continuously with a 500ms ring buffer. On PTT press, the buffer is drained as the first audio chunk to avoid clipping the first syllable.

## Related

- [Core-Agent IPC](core-agent.md) — Tool execution and telemetry (port 7200)
- [Jarvis Launcher](../jarvis-launcher.md) — Full launcher documentation
