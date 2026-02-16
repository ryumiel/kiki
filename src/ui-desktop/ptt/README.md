# PTT (Push-to-Talk) Module

## Purpose

Joystick PTT detection, channel mapping, and event production for the audio streaming pipeline. Detects physical button presses, maps them to radio/ICS channels, and emits events for downstream audio routing.

## Public API / Entry Points

**`PttHandler`** — Main interface:
- `new()` — Create handler with bounded event channels
- `press(channel)` / `release(channel)` — Emit PTT events
- `get_state()` — Snapshot current bindings and active channel
- `start_capture(channel)` — Listen for next joystick button press

**`resolve_channel_context()`** — Channel resolution:
- Maps `PttChannel` → radio frequency → recipient lookup
- Handles Radio1, Radio2, ICS, JarvisDirect, ReservedMp

## Key Types

- `PttEvent` — `Pressed(PttChannel)` | `Released(PttChannel)`
- `PttChannel` — Radio1 | Radio2 | Ics | JarvisDirect | ReservedMp
- `PttChannelContext` — Enriched context: channel, frequency, recipient, type
- `RecipientType` — Radio | Ics | JarvisDirect | ReservedMp (for comm routing)
- `JoystickButton` — device_uuid, device_name, button_code

## Architecture

**Producer-consumer pattern**:
- `PttHandler` produces events from joystick input (bounded `mpsc::channel(32)`)
- Main PTT event loop consumes events and routes to audio bridge
- Channel resolution (`channel.rs`) enriches events with frequency/recipient context
- Joystick listener (`joystick.rs`) detects button state changes via gilrs

## Related

- **Downstream**: [Launcher-Agent Audio IPC](../../../docs/ipc/launcher-agent-audio.md)
- **Concurrency**: [PTT Audio Concurrency](.context/ptt-audio-concurrency.md)
- **Consumer**: PTT event loop in `src/ui-desktop/main.rs`
