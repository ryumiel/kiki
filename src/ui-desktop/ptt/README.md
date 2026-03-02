# PTT (Push-to-Talk) Module

## Purpose

Joystick PTT detection, channel mapping, and event production for the audio streaming pipeline. Detects physical button presses, maps them to radio/ICS channels, and emits events for downstream audio routing.

## Public API / Entry Points

**`PttHandler`** — Main interface:
- `new()` — Create handler with bounded event channels
- `press(channel)` / `release(channel)` — Emit PTT events
- `get_state()` — Snapshot current bindings and active channel
- `start_listening(channel)` — Listen for next joystick button press

**`resolve_channel_context()`** — Channel resolution:
- Maps `PttTxSlot` → radio frequency → recipient lookup
- Handles TX1, TX2, TX3 (ICS), TX4 (SystemAgent)

## Key Types

- `PttEvent` — `Pressed(PttTxSlot)` | `Released(PttTxSlot)`
- `PttTxSlot` — TX1 | TX2 | TX3 | TX4
- `PttChannelContext` — Enriched context: channel, frequency, recipient, type
- `RecipientType` — Radio | Ics | SystemAgent (for comm routing)
- `JoystickButton` — device_uuid, device_name, button_code

## Architecture

**Producer-consumer pattern**:
- `PttHandler` produces events from joystick input (bounded `mpsc::channel(32)`)
- Main PTT event loop consumes events and routes to audio bridge
- Channel resolution (`channel.rs`) enriches events with frequency/recipient context
- Joystick listener (`joystick.rs`) detects button state changes via gilrs

### Event loop submodules

- `event_loop.rs` — thin orchestrator + compatibility wrappers
- `event_loop/press.rs` — press lifecycle orchestration (audio/session startup)
- `event_loop/release.rs` — release lifecycle orchestration (finalize/dispatch/end)
- `event_loop/session.rs` — session model + terminal-state transition authority
- `event_loop/tasks.rs` — background worker loops (partials/backpressure/timeout)
- `event_loop/feedback.rs` — UX/overlay/SFX feedback helpers
- `event_loop/context.rs` — TX-slot/channel context resolution helpers

## Related

- **Downstream**: [Launcher-Agent Audio IPC](../../../docs/ipc/launcher-agent-audio.md)
- **Concurrency**: [PTT Audio Concurrency](../../../.context/ptt-audio-concurrency.md)
- **Consumer**: PTT event loop in `src/ui-desktop/ptt/event_loop.rs`
