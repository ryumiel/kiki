# UI Desktop Module

## Purpose

Tauri GUI entry point and desktop integration layer. This is a **thin wrapper** — business logic delegates to `src/core/` (especially `speech/actor.rs` `SpeechHandle` for PTT and `speech/dispatch.rs` for intent dispatch).

Responsibilities:
- Tauri window and system tray lifecycle
- Audio device management (input/output)
- PTT event loop and voice pipeline orchestration
- Process management (agent service launcher)
- VR overlay integration (Windows)
- Settings persistence (audio levels, PTT bindings)

## Public API

All `#[tauri::command]` functions are exported to the frontend via IPC:

### Audio Management
- `start_audio_capture(device_name: Option<String>)` — Begin microphone input
- `stop_audio_capture()` — Stop capture
- `get_audio_capture_status()` → `AudioCaptureStatus`
- `get_audio_input_level()` → f32 (RMS dB)
- `set_output_device(device_name: String)` — Switch playback device
- `set_lane_volume(lane: String, volume: f32)` — Control agent/sfx/system volume
- `play_voice_sample(voice_id: String)` — Play .opus voice file

### PTT (Push-to-Talk)
- `get_ptt_state()` → `PttState` (bindings + active channel)
- `set_ptt_binding(channel: PttTxSlot, binding: Option<PttBinding>)` — Map joystick button
- `start_ptt_listening(channel: PttTxSlot)` — Begin button capture
- `stop_ptt_listening()` — End capture
- `poll_captured_binding()` → `Option<CapturedBinding>` — Get captured button
- `simulate_ptt(channel: PttTxSlot, pressed: bool)` — Test PTT (dev)

### Process Management
- `start_agent()` — Launch agent service subprocess
- `stop_agent()` — Terminate agent
- `restart_agent()` — Restart agent
- `get_process_status()` → `Vec<ProcessStatus>`
- `detect_dcs_paths()` → `DcsPathsResult` (registry scan)

### VR & Preview (Windows)
- `update_vr_preview(settings: VrSettings)` — Send overlay config
- `launch_preview()` — Start vr-compositor preview
- `stop_preview()` — Terminate preview

### Core Runtime
- `start_core()` — N/A (core auto-starts in setup)
- `stop_core()` — Signal core shutdown
- `get_core_health()` → JSON health status
- `get_core_state()` → Unified world model snapshot
- `get_app_mode()` → "dev" | "installed" | "custom"

### Settings & Config
- `get_settings()` / `save_settings()` — JSON persistence
- `get_env_value(key)` / `set_env_value(key, value)` — Environment variable access
- `get_all_env_values()` → Map of env vars
- `get_all_config_keys()` → Array of config key names

### Window Management
- `show_window()` — Restore and focus
- `hide_window()` — Hide to tray

## Sub-Modules

- **`audio/`** — Audio capture, device enumeration, mixer, SFX bank
  - `capture.rs` — Mic input with ring buffer preroll
  - `devices.rs` — WASAPI device enumeration
  - `mixer.rs` — Lane-based mixing (agent, sfx, system)
  - `sfx.rs` — Sound effect playback + resampling

- **`bridge/`** — WebSocket client to Agent Service audio endpoint
  - See [`bridge/README.md`](./bridge/README.md)

- **`ptt/`** — PTT detection and channel routing
  - See [`ptt/README.md`](./ptt/README.md)

- **`overlay/`** — VR overlay communication (Windows)
  - Manages `VrOverlayHandle` lifecycle on dedicated thread
  - Receives VR payloads from `CoreRuntime` via broadcast channel

- **`overlay_bridge.rs`** — Helper for emitting overlay messages to frontend

- **`supervisor/`** — Process spawning and monitoring (agent service)
  - Port conflict detection via TCP bind

- **`settings.rs`** — JSON settings file I/O (audio, PTT, VR)

- **`env_config.rs`** — Tauri environment variable access layer

- **`platform.rs`** — Platform detection (Linux/WSL, tray functionality)

## Dependencies

- `tauri` (v2) — Desktop app framework, IPC
- `naval_aviation_core` — `CoreRuntime`, `SpeechHandle`, `dispatch_tool_request`, `WorldModel`
- `jarvis-vr` — VR overlay (Windows, !Send COM types)
- `gilrs` — Joystick input
- `cpal` — Audio device enumeration
- `tokio` — Async runtime
- `opusic_c` — Opus audio codec (voice sample playback)
- `parking_lot::Mutex` — Fast mutual exclusion
- `tokio::sync::{Mutex, RwLock, broadcast, mpsc, watch}` — Channel primitives

## Architecture Highlights

**Thin wrapper design**: UI owns lifecycle management (window, tray, process spawn). Business logic resides in `src/core/`:
- Intent recognition → `naval_aviation_core::speech::SpeechHandle` (actor) + `speech::dispatch::dispatch_tool_request()`
- Audio playback → Implements `AudioPlaybackSink` trait, delegates to `AudioMixer`
- World model updates → Monitored via read-only `RwLock<WorldModel>` snapshots

**PTT event loop** (main.rs lines 996–1314):
- Drains and coalesces stale events for latency reduction
- Lazy bridge reconnection on PTT press (not at startup)
- Updates `ActiveTx` watch channel for world model broadcast
- Handles both radio (context-aware) and direct (stub) channels

**Non-blocking audio callback**: `MixerHandle` implements `AudioPlaybackSink`, allowing core to write PCM16 samples without blocking the recognizer thread.

**VR overlay isolation**: `VrOverlayHandle` (Windows) runs on dedicated thread due to !Send COM constraints. Main thread sends payloads via broadcast channel.

## Related Documentation

- [`bridge/README.md`](./bridge/README.md)
- [`ptt/README.md`](./ptt/README.md)
- [Speech Pipeline (Core)](../core/speech/README.md)
- [Architecture Overview](../../docs/arch/overview.md)
