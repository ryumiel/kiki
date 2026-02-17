# Core Module

## Purpose
The `core` module is the authoritative local logic provider for the Jarvis system. It handles DCS telemetry ingestion, world model state management, rule evaluation (checklists, coaching), and tool execution.

## Public API / entry points
- `CoreRuntime`: The primary async runtime that coordinates all core activities.
- `WorldModel`: Unified state container for DCS telemetry (DCS-BIOS, Lua, VAICOM).
- `ContextSnapshotV2`: The authoritative serialized state used by external services.
- `AudioMixer`: Lane-based mixer for concurrent audio playback.

## Dependencies
- `tokio`: Async runtime.
- `serde`: Serialization/deserialization.
- `cpal`: Cross-platform audio library.
- `gilrs`: Gamepad/Joystick input for PTT.

## Quickstart
The core is typically used as a library by the `launcher` or as a standalone binary via `src/cli/`.
