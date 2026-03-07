# UI Desktop Module

## Purpose

Tauri GUI entry point and desktop integration layer. This is a **thin wrapper** — business logic delegates to `src/core/` (especially `speech/actor.rs` `SpeechHandle` for PTT and `speech/dispatch.rs` for intent dispatch).

Responsibilities:
- Tauri window and system tray lifecycle
- Audio device management (input/output)
- PTT event loop and voice pipeline orchestration
- Process management (agent service supervision)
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

### Device Enumeration
- `get_input_devices()` → `Vec<AudioDevice>` — List audio input devices
- `get_output_devices()` → `Vec<AudioDevice>` — List audio output devices

### PTT (Push-to-Talk)
- `get_ptt_state()` → `PttState` (bindings + active channel)
- `get_ptt_slot_info()` → `Vec<PttSlotInfo>` — Radio name, frequency, recipients per slot
- `set_ptt_binding(channel: PttTxSlot, binding: Option<PttBinding>)` — Map joystick button
- `start_ptt_listening(channel: PttTxSlot)` — Begin button capture
- `stop_ptt_listening()` — End capture
- `poll_captured_binding()` → `Option<CapturedBinding>` — Get captured button
- `simulate_ptt(channel: PttTxSlot, pressed: bool)` — Test PTT (dev)
- `run_ptt_smoke(channel: PttTxSlot, hold_ms: Option<u64>)` → `PttSmokeResult` — Automated PTT press/release cycle for testing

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

### Intent Testing
- `list_recipient_classes()` → `Vec<RecipientClass>` — All loaded recipient classes
- `list_intents_for_class(class: RecipientClass)` → `Vec<IntentEntry>` — Intents for a class
- `start_test_recognition(class: RecipientClass)` — Start test recognition session
- `stop_test_recognition()` → `TestRecognitionResult` — Stop and get matched intent
- `list_wav_fixtures(class: RecipientClass)` → `Vec<WavFixture>` — Available WAV test files
- `test_recognition_with_wav(class: RecipientClass, fixture_name: String)` → `TestRecognitionResult` — Test recognition with a WAV file

## Sub-Modules

- **`audio/`** — Audio capture, device enumeration, mixer, SFX bank
  - `capture.rs` — Mic input with ring buffer preroll
  - `codec.rs` — OGG/Opus decoding for voice sample playback
  - `devices.rs` — CPAL device enumeration (`get_input_devices`, `get_output_devices`)
  - `mixer.rs` — Lane-based mixing (agent, sfx, system)
  - `sfx.rs` — Sound effect playback + resampling

- **`bridge.rs`** — Re-export shim for `kiki_platform::bridge` (WebSocket client)

- **`commands/`** — Tauri command handlers extracted by domain
  - `audio.rs` — Audio capture/playback commands
  - `ptt.rs` — PTT state, bindings, smoke test
  - `status.rs` — Core health, DCS paths, app mode
  - `process.rs` — Window management, core/agent lifecycle
  - `vr.rs` — VR preview and overlay settings
  - `test_recognition.rs` — Intent testing tab commands

- **`ptt/`** — PTT detection, channel routing, and event loop
  - `event_loop.rs` — Central PTT press/release orchestrator
  - `channel.rs` — Channel context resolution (TX slot → frequency → recipient)
  - `handler.rs` — Joystick button → PTT event production
  - `joystick.rs` — gilrs joystick listener (dedicated thread)
  - `event_loop_tests.rs` — Integration tests for PTT event loop
  - See [`kiki-runtime/src/ptt/`](../../kiki-runtime/src/ptt/) for implementation

- **`overlay_bridge.rs`** — Helper for emitting overlay messages to frontend

- **`supervisor/`** — Process spawning and monitoring (agent service)
  - Port conflict detection via TCP bind

- **`wiring.rs`** — `RuntimeWiring` struct — Tauri-independent subsystem init
  - `new(Handle)` — Builds all subsystems (testable without Tauri)
  - `wire_tauri(app)` — Connects Tauri-dependent pieces (PTT loop, VR, joystick, event forwarding)

- **`ux_events.rs`** — UX event payload types and fire-and-forget emission helpers
  - `UxEventSink` trait with `AppHandle` and test `CollectingEventSink` impls

- **`settings.rs`** — JSON settings file I/O (audio, PTT, VR, DCS, services)

- **`env_config.rs`** — Tauri environment variable access layer

- **`platform.rs`** — Platform detection (Linux/WSL, tray functionality)

## Dependencies

- `tauri` (v2) — Desktop app framework, IPC
- `naval_aviation_core` — `CoreRuntime`, `SpeechHandle`, `PttDispatcher`, `WorldModel`, `IntentCatalog`, `GrammarManager`
- `kiki-vr` — VR overlay (Windows, !Send COM types)
- `kiki-utils` — DCS installation detection
- `gilrs` — Joystick input
- `cpal` — Audio device enumeration and capture/playback streams
- `tokio` — Async runtime
- `tokio-tungstenite` — WebSocket client (bridge)
- `futures-util` — Sink/Stream utilities (bridge WS)
- `opusic_c` — Opus audio codec (voice sample playback)
- `rubato` — Audio resampling (SincFixedIn)
- `ringbuf` — Lock-free ring buffer for audio preroll
- `ogg` — OGG container demuxing
- `parking_lot::Mutex` — Fast mutual exclusion
- `tokio::sync::{Mutex, RwLock, broadcast, mpsc, watch}` — Channel primitives

## Architecture Highlights

**Thin wrapper design**: UI owns lifecycle management (window, tray, process spawn). Business logic resides in `src/core/`:
- Intent recognition → `naval_aviation_core::speech::SpeechHandle` (actor) + `speech::ptt_dispatcher::PttDispatcher`
- Audio playback → Implements `AudioPlaybackSink` trait, delegates to `AudioMixer`
- World model updates → Monitored via read-only `RwLock<WorldModel>` snapshots

**PTT event loop** (`ptt/event_loop.rs`):
- Drains and coalesces stale events for latency reduction
- Lazy bridge reconnection on PTT press (not at startup)
- Updates `ActiveTx` watch channel for world model broadcast
- Handles radio (context-aware), ICS, and SystemAgent channels
- Intent dispatch via `PttDispatcher::dispatch()` on release

**Non-blocking audio callback**: `MixerHandle` implements `AudioPlaybackSink`, allowing core to write PCM16 samples without blocking the recognizer thread.

**VR overlay isolation**: `VrOverlayHandle` (Windows) runs on dedicated thread due to !Send COM constraints. Main thread sends payloads via broadcast channel.

## Related Documentation

- [`kiki-runtime/src/bridge/`](../../kiki-runtime/src/bridge/) (bridge implementation)
- [`kiki-runtime/src/ptt/`](../../kiki-runtime/src/ptt/) (PTT implementation)
- [desktop-settings-and-toolchain.md](desktop-settings-and-toolchain.md)
- [Speech Pipeline](../../kiki-speech/README.md)
- [Architecture Overview](../../docs/arch/overview.md)
