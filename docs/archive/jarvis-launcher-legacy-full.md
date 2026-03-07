# Jarvis Launcher

> **Status**: Complete (All 7 Phases Implemented)  
> **Version**: 0.1.0  
> **Location**: `launcher/`  
> **Framework**: Tauri 2.0 + React + TypeScript

Lightweight VR-ready native desktop application that replaces the Electron-based `desktop-overlay/`. Serves as the primary control surface for Jarvis, handling audio capture, PTT detection, process orchestration, and DCS integration.

## Table of Contents

- [Quick Start](#quick-start)
- [Architecture Overview](#architecture-overview)
- [Core Features](#core-features)
  - [System Tray & Settings](#system-tray--settings)
  - [Process Orchestration](#process-orchestration)
  - [Audio Engine](#audio-engine)
  - [PTT (Push-To-Talk)](#ptt-push-to-talk)
  - [DCS Integration](#dcs-integration)
    - [Context Bridge](#context-bridge)
    - [Debug Overlay](#debug-overlay)
- [Technical Deep Dive](#technical-deep-dive)
- [API Reference](#api-reference)
- [Development Guide](#development-guide)
- [Troubleshooting](#troubleshooting)

---

## Quick Start

### Prerequisites
- Node.js 18+
- Rust toolchain with `rust-lld` linker
- WebView2 Runtime (bundled by Tauri on Windows)

### Development

```powershell
# From repository root
cd launcher

# Install frontend dependencies
npm install

# Run in development mode
npm run tauri dev
```

### Production Build

```powershell
cd launcher
npm run tauri build
# Output: target/release/launcher.exe
```

---

## Architecture Overview

```
+-------------------------------------------------------------------------+
|                          JARVIS LAUNCHER (Tauri 2.0)                     |
|  +--------------------------------------------------------------------+ |
|  | Rust Backend                                                        | |
|  |  +-- Settings Manager (%APPDATA%/jarvis/settings.json)             | |
|  |  +-- Process Supervisor (Windows Job Objects)                      | |
|  |  |     +-- agent-service lifecycle                                 | |
|  |  |     +-- Crash-safe cleanup (KILL_ON_JOB_CLOSE)                  | |
|  |  +-- Integrated Core Library                                        | |
|  |  |     +-- Real-time DCS context (DCS-BIOS + VAICOM)               | |
|  |  |     +-- Rule evaluation & tool execution                        | |
|  |  +-- Audio Engine (cpal + WASAPI)                                  | |
|  |  +-- DCS Integration                                               | |
|  |  |     +-- Auto-detection (autoupdate.cfg parsing)                 | |
|  |  |     +-- VAICOM script installation (UAC elevation)              | |
|  +--------------------------------------------------------------------+ |
|  +--------------------------------------------------------------------+ |
|  | WebView Frontend (React + TypeScript)                               | |
|  |  +-- Sidebar Navigation (Dashboard, Comms, Telemetry, Intents, Settings) | |
|  |  +-- Dashboard (Service Status, Quick Actions)                     | |
|  |  +-- Comms & Transcripts (Jarvis Message Log)                      | |
|  |  +-- Telemetry (Core State Inspector, Raw Data)                    | |
|  |  +-- Intent Testing (Vosk Recognition Testing)                     | |
|  |  +-- Settings (General, VR Overlay, Audio, PTT)                    | |
|  +--------------------------------------------------------------------+ |
+-------------------------------------------------------------------------+
          |                    |
          | WS (Audio)         | runas
          v                    v
+---------------------+  +------------------------+
|   agent-service     |  | elevated-helper        |
|   (xAI/LiveKit)     |  | (DCS script install)   |
+---------------------+  +------------------------+
```

### Data Flow

1. **Audio Capture**: Always-on with 500ms ring buffer
2. **PTT Detection**: Cross-platform joystick listener via gilrs on dedicated thread
3. **Channel Resolution**: PTT channel → VAICOM radio frequency → recipient lookup
4. **No-Listener Detection**: Blocks audio and shows overlay notification when no recipient on channel
5. **Streaming**: JSON WebSocket frames to Agent Service audio server (port 8080)
6. **Process Lifecycle**: Windows Job Objects ensure cleanup on crash

---

## Core Features

### Audio Devices

**Location**: `launcher/src/components/audio/AudioPttTab.tsx`

The Audio & PTT tab provides centralized management for audio input/output devices and levels.

**Features**:
- **Device Selection**: Dropdowns for selecting input (microphone) and output (speakers/headset) devices.
- **Volume Sliders**: Individual sliders for input and output volume (0–100%), persisted to `settings.json`.
- **Input Level Meter**: Real-time VU bar showing RMS levels during active capture.
- **Play Sample**: Plays the selected xAI voice through the chosen output device to verify configuration.
- **Persistence**: "Save Audio Settings" button commits device and volume selections to disk.
- **Error Handling**: Inline display for playback or capture failures.

### Voice Configuration

**Location**: `launcher/src/components/settings/SettingsTab.tsx`

Configures the AI agent's voice profile using xAI Grok's native voices.

**Configuration**:
- **Voice Selection**: Dropdown in Settings tab featuring 5 distinct voices:
  - **Ara**: Warm, friendly (xAI default)
  - **Eve**: Energetic, upbeat
  - **Leo**: Authoritative, strong
  - **Rex**: Confident, clear
  - **Sal**: Smooth, balanced (Jarvis default)
- **Persistence**: Selection is saved to `settings.json` as `xai.voice`.
- **Note**: The `agent-service` reads xAI voice/model preferences from `settings.json` (and uses the launcher-injected API key for auth). A restart may be required depending on how the session is managed.

### State Viewer

The Status tab includes a **State Viewer** for inspecting the full core state:

- **View State** button opens a modal showing all backend data in foldable sections
- Sections adapt dynamically to backend schema changes — no frontend updates needed when new fields are added
- **Copy JSON** button copies the full state JSON to clipboard with "Copied!" feedback
- Modal snapshots state at open time (does not live-update while open)

### DCS Auto-Detection

**Location**: `src/ui-desktop/dcs/detect.rs`

Automatically discovers DCS World installations and user profile paths to simplify setup.

**Features**:
- **Automatic Pathing**: Uses `jarvis-utils` to scan standard installation directories and the user's `Saved Games` folder.
- **UI Display**: Detected paths for "DCS Root" and "Saved Games" are displayed in the Settings tab.
- **Manual Override**: Users can manually specify paths if auto-detection fails or multiple installations exist.
- **Re-detect**: One-click re-scan button to refresh path information.

### System Tray & Settings

**Location**: `src/ui-desktop/settings.rs`, `src/ui-desktop/main.rs`


The launcher runs primarily from the system tray with an optional settings window.

**Settings Structure**:
```rust
pub struct Settings {
    pub version: u32,
    pub settings_folder: Option<String>,
    pub audio: AudioSettings,
    pub ptt: PttSettings,
    pub dcs: DcsSettings,
    pub services: ServiceSettings,
}

/// v2 PTT binding configuration for a single channel.
pub struct PttBindingConfig {
    pub device_uuid: Option<String>,
    pub device_name: String,
    pub button_code: u32,
    pub display_name: String,
}

/// v2 PTT settings with multi-binding support.
pub struct PttSettings {
    pub enabled: bool,
    pub bindings: HashMap<PttTxSlot, PttBindingConfig>,
}
```

**Persistence Path**: `%APPDATA%\jarvis\settings.json`

**Tray Features**:
- Left-click: Toggle window visibility
- Right-click: Menu (Show/Hide/Quit)
- Runs minimized to tray by default
- **WSL**: Tray is non-functional (D-Bus socket unavailable); the window is forced visible on startup

---

### Process Orchestration

**Location**: `src/ui-desktop/supervisor/`

Uses Windows Job Objects for crash-safe process management.

**Key Implementation** (`process.rs`):
```rust
// Job Object ensures children die when launcher crashes
let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
```

**Managed Processes**:

| Process | Path | Description |
|---------|------|-------------|
| `agent-service` | `agent-service/` (npm run dev) | xAI realtime voice |

**Tauri Commands**:
- `start_agent()` / `stop_agent()`
- `get_process_status()` -> `Vec<ProcessStatus>`
- `get_core_state()` -> `Value` (integrated core status)

**ProcessStatus**:
```rust
pub struct ProcessStatus {
    pub name: String,
    pub state: ProcessState,  // Stopped, Starting, Running, Stopping, Failed(reason)
    pub pid: Option<u32>,
    pub uptime_seconds: Option<u64>,
}
```

---

### Audio Engine

**Location**: `src/ui-desktop/audio/`

Low-latency audio capture using `cpal` with WASAPI backend.

**Architecture**:
```
Microphone -> cpal stream -> Ring Buffer (500ms) -> [PTT gate] -> Chunk Queue
                                    |                                  |
                                    +-- Pre-roll on PTT press          +-- WebSocket
```

**Key Parameters**:

| Parameter | Value | Rationale |
|-----------|-------|-----------|
| Sample Rate | 16kHz | Voice-optimized |
| Channels | Mono | Voice single-source |
| Chunk Size | 320 samples (20ms) | Low-latency streaming |
| Pre-roll Buffer | 8000 samples (500ms) | Capture first syllable |

**Device Enumeration** (`devices.rs`):
```rust
#[tauri::command]
pub fn get_input_devices() -> Result<Vec<AudioDevice>, String>

#[tauri::command]
pub fn get_output_devices() -> Result<Vec<AudioDevice>, String>
```

**Capture** (`capture.rs`):
- Continuous capture (always-on when started)
- `start(device_name)`: Start capture on specified device
- `stop()`: Stop capture and release device
- `get_status()`: Returns `AudioCaptureStatus` with running state and active device
- `on_ptt_press()`: Returns pre-roll, enables streaming
- `on_ptt_release()`: Returns remaining samples, disables streaming

#### Audio Stack

The launcher implements a robust audio pipeline for both capturing pilot voice and playing back AI voice samples.

- **Voice Sample Format**: Samples are stored as Ogg Opus files (`.opus` extension per RFC 7845) to minimize disk footprint while maintaining high fidelity.
- **Decoding Pipeline**: `ogg::PacketReader` parses the OGG container → `opusic_c::Decoder` decodes Opus packets to PCM16 → `AudioPlayback` manages the resampler (`rubato`) and output stream.
- **Build Integration**: `opusic-sys` (a transitive dependency of `opusic-c`) bundles the libopus C source and compiles it automatically via `cmake` during the standard `cargo build` process. No external dependencies like `vcpkg` or `pkg-config` are required.
- **Resampling**: All internal audio processing occurs at 48kHz (Opus native rate); the `rubato` resampler handles the conversion to the active output device's native sample rate.

**Tauri Commands**:

- `start_audio_capture(device_name: Option<String>)` - Start capturing from device
- `stop_audio_capture()` - Stop audio capture
- `get_audio_capture_status()` -> `AudioCaptureStatus` - Get current capture status

---

### PTT (Push-To-Talk)

**Location**: `src/ui-desktop/ptt/`

Multi-channel joystick input system using cross-platform `gilrs` listener.

**Architecture**: `gilrs`-based cross-platform joystick input (works on Windows + Linux)

**Why Joystick (not Raw Input)?**
- HOTAS-native, cross-platform, no vendor remapping needed
- Channel-aware (Radio 1, Radio 2, ICS, etc.)
- Works when application is unfocused (VR-critical)

**PTT Binding Structures**:
```rust
/// TX slots (4 slots: TX1=ARC-159, TX2=ARC-182, TX3=ICS, TX4=System+Agent)
pub enum PttTxSlot { TX1, TX2, TX3, TX4 }

pub struct JoystickButton {
    pub device_uuid: Option<String>,
    pub device_name: String,
    pub button_code: u32,
}

pub struct PttBinding {
    pub button: JoystickButton,
    pub display_name: String,
}

pub struct PttState {
    pub active_channel: Option<PttTxSlot>,
    pub bindings: HashMap<PttTxSlot, PttBinding>,
    pub is_listening: bool,
    pub listening_channel: Option<PttTxSlot>,
}
```

**Channel Resolution** (`channel.rs`):
Maps `PttTxSlot` → VAICOM radio frequency (via `VaicomRadioState`) → recipient lookup (via `RecipientRegistry`).
Returns `PttChannelContext`: `channel`, `radio_name`, `frequency_mhz`, `recipient`, `recipient_type`.

**No-Listener Detection**:
If `has_listener()` returns false, PTT press is blocked and an overlay notification is emitted via `overlay_bridge::emit_overlay()`. This prevents the AI from listening when no one is tuned in on that radio.

**PTT Binding Persistence**:
- **Auto-Save**: Bindings are automatically persisted to `settings.json` immediately upon binding a button or clearing a channel.
- **Startup Loading**: Saved bindings are automatically loaded from `settings.json` and applied to the `PttHandler` when the application starts.
- **Migration**: Settings v2 migration logic automatically handles the transition from older PTT formats to the current multi-channel system.

**Key Binding Capture**:
The PTT handler supports a "listening mode" for capturing new joystick bindings:
1. Frontend calls `start_ptt_listening(channel)` — any stale captured binding from a previous session is automatically drained
2. Handler sets listening for that specific channel
3. On next joystick button press, a `CapturedBinding { channel, binding }` is created and listening mode ends
4. Frontend polls `poll_captured_binding()` on every tick (regardless of listening state) to retrieve the self-describing `CapturedBinding`
5. Frontend calls `set_ptt_binding(captured.channel, captured.binding)` using the channel embedded in the capture result

**Tauri Commands**:
- `get_ptt_state()` -> `PttState` - Multi-channel state with all bindings
- `set_ptt_binding(channel: PttTxSlot, binding: Option<PttBinding>)` - Set binding for specific TX slot
- `start_ptt_listening(channel: PttTxSlot)` - Enter binding capture for specific TX slot
- `stop_ptt_listening()` - Cancel binding capture
- `poll_captured_binding()` -> `Option<CapturedBinding>` - Poll captured joystick button (returns channel + binding)

---

### DCS Integration

**Location**: `src/ui-desktop/dcs/`

Auto-detection and script management for DCS World.

**Detection** (`detect.rs`):
- Scans common installation paths
- Parses `autoupdate.cfg` for version/branch
- Checks VAICOM script status

```rust
const DCS_PATHS: &[&str] = &[
    r"C:\Program Files\Eagle Dynamics\DCS World",
    r"C:\Program Files\Eagle Dynamics\DCS World OpenBeta",
    r"D:\DCS World",
    r"D:\DCS World OpenBeta",
];
```

**Script Installation** (`scripts.rs`):
Uses UAC elevation via `ShellExecuteExW` with `"runas"` verb.

**IPC Pattern** (since stdout capture is unreliable with UAC):
1. Launcher generates nonce result file path
2. Launches `elevated-helper` with `--result-path`
3. Helper writes JSON result to file
4. Launcher reads result after process completes

---

### Context Bridge

**Location**: `src/ui-desktop/bridge/`

WebSocket client connecting to the Agent Service's audio server for PTT-gated audio streaming.

**BridgeClient** (`stream.rs`):
- Lazy connection to `ws://localhost:8080/audio` on first PTT press
- Sends JSON `ptt_start` frame with channel context
- Streams binary audio frames (pre-roll + continuous chunks)
- Sends final frame with `is_final` flag on PTT release
- Uses a **persistent writer actor** to ensure thread-safe, non-blocking WebSocket access

```rust
pub struct BridgeClient {
    control_tx: Option<mpsc::Sender<WriterControl>>,
    audio_tx: Option<mpsc::Sender<AudioChunk>>,
    writer_handle: Option<JoinHandle<()>>,
    pub audio_capture: Arc<AudioCapture>,
    pub streaming: Arc<AtomicBool>,
    session_counter: u64,
    channel_context: Option<PttChannelContext>,
}
```

For detailed concurrency analysis, see [PTT Audio Concurrency Deep Dive](../../.context/ptt-audio-concurrency.md).

**Audio Streaming Protocol**:
The bridge uses a **persistent writer actor** that owns the WebSocket connection exclusively. PTT events trigger `Start`/`FinalFrame` control commands and audio chunk streams via separate mpsc channels, with session IDs ensuring rapid toggle safety.

1. **PTT Start (JSON)**: Single text frame with channel context
   ```json
   {
     "type": "ptt_start",
     "ptt_channel": {
       "channel": "TX1",
       "radio_name": "UHF",
       "frequency_mhz": 265.0,
       "recipient": "Texaco",
       "recipient_type": "Radio"
     }
   }
   ```

2. **Audio Frames (Binary)**: Continuous binary frames with PCM16 samples
   - Format: `[msg_type(1B) | sample_rate(4B LE) | flags(1B) | payload(N bytes)]`
   - `msg_type`: `0x02` (audio_capture)
   - `flags` bit 0: `is_final` (set on PTT release)
   - `payload`: Raw PCM16 little-endian mono samples

See [Launcher-Agent Audio](../ipc/launcher-agent-audio.md) for full protocol specification.

**Latency Budget**:

| Stage | Time |
|-------|------|
| PTT Detection | <5ms |
| Buffer Drain | <10ms |
| WebSocket Send | <5ms |
| **First Audio Chunk** | **<20ms** |

---

### Debug Overlay

The Debug Overlay tab is a 5-panel development dashboard for monitoring Jarvis runtime state:

- **Jarvis Message Log** — Scrollable transcript of all agent/pilot messages with status bar showing agent connection state
- **PTT & Audio Status** — Real-time audio capture status, PTT active state, active channel, and device names
- **Dev Controls** — PTT simulation buttons for each TX slot (TX1 ARC-159, TX2 ARC-182, TX3 ICS, TX4 System+Agent)
- **Core State Inspector** — DCS, VAICOM, and Agent connection status from the unified state API
- **Agent Status** — Agent service connection and xAI connection status

The panels are arranged in a CSS grid layout with the message log spanning the left column.

> **Note**: The Debug Overlay tab is distinct from the popup notification overlay (`OverlayEvent` system), which displays transient messages in the corner of the screen during flight.


---

## Technical Deep Dive

### Windows Job Objects (Crash Safety)

**Problem**: If the launcher crashes, child processes become zombies.

**Solution**: Windows Job Objects with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`:
- Job handle attached to launcher process
- All spawned children assigned to job
- When launcher exits (for ANY reason), Windows kills all children

```rust
// Created once at startup
let job = CreateJobObjectW(None, None)?;

let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
SetInformationJobObject(job, JobObjectExtendedLimitInformation, &info, ...)?;

// For each child process
let process_handle = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, false, pid)?;
AssignProcessToJobObject(job, process_handle)?;
```

### Always-On Audio Capture (Ring Buffer)

**Problem**: Starting capture on PTT press clips the first syllable.

**Solution**: Continuous capture with ring buffer pre-roll:
- Audio always captured to 500ms ring buffer
- On PTT press: drain buffer for pre-roll, start streaming
- No latency penalty for context lookup

```rust
pub fn on_ptt_press(&self) -> Vec<i16> {
    // Return pre-roll from ring buffer
    let preroll: Vec<i16> = self.ring_buffer.lock().iter().copied().collect();
    self.ptt_active.store(true, Ordering::Relaxed);
    preroll
}
```

### UAC Elevation with Result File IPC

**Problem**: `ShellExecuteEx` with `"runas"` doesn't reliably capture stdout.

**Solution**: Result file pattern:
1. Generate unique result file path with nonce
2. Pass path to elevated helper
3. Helper writes JSON result atomically (write .tmp, rename)
4. Launcher reads result after process completes

```rust
// In elevated helper
let tmp_path = result_path.with_extension("tmp");
fs::write(&tmp_path, json.to_string())?;
fs::rename(&tmp_path, &result_path)?;
```

### Binary Audio Streaming Protocol

**Problem**: Audio must be streamed with minimal latency while including channel context (radio, frequency, recipient).

**Solution**: Hybrid protocol with JSON context frame followed by binary audio frames:
- **PTT Start (JSON)**: Single text frame with `ptt_channel` context (radio name, frequency MHz, resolved recipient, recipient type)
- **Audio Frames (Binary)**: Continuous binary frames with PCM16 samples, pre-roll on PTT press, final frame on PTT release
- Agent Service uses channel context to build appropriate AI system prompts
- See [Launcher-Agent Audio](../ipc/launcher-agent-audio.md) for full protocol specification

---

## API Reference

### Tauri Commands

| Command | Arguments | Returns | Description |
|---------|-----------|---------|-------------|
| `get_settings` | - | `Settings` | Load persisted settings |
| `save_settings` | `settings: Settings` | `()` | Persist settings to disk |
| `detect_dcs` | - | `DcsInfo` | Legacy DCS detection |
| `detect_dcs_paths` | - | `DcsPathsResult` | Auto-detect DCS installation and Saved Games paths |
| `get_dcs_saved_games_path` | - | `Option<String>` | Find DCS Saved Games folder |
| `install_vaicom_scripts` | `dcs_root, backup_dir` | `ScriptResult` | Install VAICOM scripts (UAC) |
| `restore_dcs_scripts` | `dcs_root, backup_dir` | `ScriptResult` | Restore original scripts (UAC) |
| `get_input_devices` | - | `Vec<AudioDevice>` | List microphones |
| `get_output_devices` | - | `Vec<AudioDevice>` | List speakers |
| `start_audio_capture` | `device_name: Option<String>` | `Result<()>` | Start audio capture on device |
| `stop_audio_capture` | - | `()` | Stop audio capture |
| `get_audio_capture_status` | - | `AudioCaptureStatus` | Get capture running/PTT state |
| `get_audio_input_level` | - | `f32` | Get real-time microphone RMS level (0.0–1.0) |
| `play_voice_sample` | `voice_id, device_name` | `Result<()>` | Play a voice sample through the output device |

| `get_ptt_state` | - | `PttState` | Get multi-channel PTT state (active channel, all bindings, listening state) |
| `set_ptt_binding` | `channel: PttTxSlot, binding: Option<PttBinding>` | `()` | Set or clear PTT binding for specific TX slot |
| `start_ptt_listening` | `channel: PttTxSlot` | `()` | Enter binding capture mode for specific TX slot (drains any stale captured binding) |
| `stop_ptt_listening` | - | `()` | Cancel binding capture mode |
| `poll_captured_binding` | - | `Option<CapturedBinding>` | Poll for captured joystick button (returns TX slot + binding) |
| `simulate_ptt` | `channel: PttTxSlot, pressed: bool` | `Result<()>` | Simulate PTT press/release (respects first-press-wins) |
| `start_agent` / `stop_agent` | - | `Result<()>` | Manage agent-service |
| `get_process_status` | - | `Vec<ProcessStatus>` | Get service status |
| `get_core_state` | - | `UnifiedStateResponse` | Returns the full unified state. Shape defined in `src/api/server.rs:84-99` (`UnifiedStateResponse`). Matches the HTTP `/v1/state` endpoint format. |
| `show_window` / `hide_window` | - | `()` | Control main window visibility |

---

## Development Guide

### Project Structure

```
launcher/
+-- src/                     # React frontend
|   +-- App.tsx              # Main application
|   +-- components/
|       +-- overlay/         # Popup overlay widgets for in-flight notifications (distinct from the Debug Overlay tab)
|       +-- audio/           # Audio & PTT management
|           +-- AudioPttTab.tsx
|       +-- StateViewerModal.tsx  — State inspection modal with dynamic foldable sections; renders any JSON shape
|       +-- StateViewerModal.css  — Styling for the state viewer modal
|   +-- assets/
|       +-- voices/          # xAI voice sample files (*.opus)
+-- src-tauri/               # Tauri configuration
|   +-- Cargo.toml           # Rust dependencies
|   +-- tauri.conf.json      # Tauri app config
+-- src/ui-desktop/          # Rust backend (integrated library)
    +-- main.rs              # Entry point, Tauri setup
    +-- lib.rs               # Library exports
    +-- settings.rs          # Settings persistence
    +-- overlay_bridge.rs    # Overlay notifications to frontend
    +-- audio/               # Audio capture/playback
    |   +-- devices.rs       # Device enumeration
    |   +-- capture.rs       # Ring buffer capture
    +-- ptt/                 # Push-to-Talk
    |   +-- handler.rs       # Multi-channel PTT state management
    |   +-- joystick.rs      # gilrs joystick listener
    |   +-- channel.rs       # Channel → frequency → recipient resolution
    +-- supervisor/          # Process management
    |   +-- process.rs       # Job Objects, lifecycle
    |   +-- health.rs        # Health checks
    +-- dcs/                 # DCS integration
    |   +-- detect.rs        # Auto-detection
    |   +-- scripts.rs       # Script installation (UAC)
    +-- bridge/              # Agent audio streaming
    |   +-- stream.rs        # BridgeClient WebSocket connection
      +-- overlay/             # Debug overlay
      |   +-- events.rs        # Event system
      +-- vr_bridge.rs          # OverlayPayload -> vr-compositor widgets (Windows)
      +-- vr/                   # VR overlay wrapper (Windows; SHM output for OpenXR layer)
```

### Key Dependencies

| Crate | Version | Purpose |
|-------|---------|---------|
| `tauri` | 2.0 | Application framework |
| `cpal` | 0.17 | Cross-platform audio |
| `ringbuf` | 0.4 | Lock-free ring buffer |
| `tokio` | 1 | Async runtime |
| `tokio-tungstenite` | 0.21 | WebSocket client |
| `windows` | 0.58 | Win32 API (Job Objects) |
| `gilrs` | 0.11 | Cross-platform joystick/gamepad input |
| `parking_lot` | 0.12 | Fast synchronization primitives |
| `opusic-c` | 0.1 | OGG Opus audio decoding (bundled libopus) |
| `ogg` | 0.9 | OGG container parsing (pure Rust) |
| `rubato` | 0.14 | High-quality audio resampling |


### Testing

```powershell
# Rust unit tests
cd launcher && cargo test

# Vitest unit tests (frontend)
cd launcher && npm test

# E2E tests (automated — starts app, runs tests, cleans up)
powershell scripts/run-e2e-launcher.ps1

# E2E: run a single spec file
powershell scripts/run-e2e-launcher.ps1 -Spec "state-viewer.spec.ts"

# E2E: with browser visible
powershell scripts/run-e2e-launcher.ps1 -Headed

# E2E: manual (two terminals)
cd launcher && npm run tauri dev          # Terminal 1
cd launcher && npm run test:e2e           # Terminal 2

# E2E: direct Playwright invocation (must include config)
cd launcher && npx playwright test --config e2e/playwright.config.ts

# Type checking
cd launcher && npm run tauri build -- --debug
```

#### E2E Testing with Playwright + CDP

The launcher uses Playwright for E2E testing, connecting to the running Tauri app via Chrome DevTools Protocol (CDP). This approach solves the Tauri 2.x + WebView2 + Windows compatibility issue where WebDriver reports `about:blank` instead of the actual app URL.

**How it works:**
1. In debug builds, the Rust code enables CDP on WebView2 via environment variable
2. Playwright connects via `chromium.connectOverCDP('http://127.0.0.1:9222')`
3. `e2e/global-setup.ts` probes CDP and auto-starts `npm run tauri dev` when needed
4. Teardown stops the spawned Tauri process tree after tests complete
5. Tests interact with the real app UI and Tauri backend

**Key files:**
```
launcher/
├── src/ui-desktop/main.rs     # CDP enabled via WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS
├── e2e/
│   ├── playwright.config.ts   # Playwright configuration
│   ├── global-setup.ts        # CDP probe + optional app startup + teardown cleanup
│   ├── fixtures.ts            # Custom tauriPage fixture (singleton page via CDP)
│   └── specs/
│       ├── navigation.spec.ts         # Tab navigation (7 tests)
│       ├── services.spec.ts           # Service controls (3 tests)
│       ├── audio-ptt.spec.ts          # Audio & PTT (13 tests)
│       ├── debug-dashboard.spec.ts    # Debug overlay panels (3 tests)
│       ├── settings-config.spec.ts    # Settings config (11 tests)
│       ├── vr-overlay-settings.spec.ts # VR overlay settings (7 tests)
│       ├── state-viewer.spec.ts       # State viewer modal & crash regression (7 tests)
│       └── ptt-smoke.spec.ts          # Non-interactive PTT smoke (ICS)
scripts/
└── run-e2e-launcher.ps1       # Automated E2E runner (start app → test → cleanup)
```

**CDP setup in Rust** (`src/ui-desktop/main.rs`):
```rust
fn main() {
    #[cfg(debug_assertions)]
    std::env::set_var(
        "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS",
        "--remote-debugging-port=9222 --disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection",
    );
    // ...
}
```

**Test coverage:** 53 tests across 8 spec files covering navigation, service controls, audio/PTT, debug dashboard, settings config, VR overlay settings, state viewer, and non-interactive PTT smoke.

### Common Issues

**"ProcessManager is not Send/Sync"**:
Windows `HANDLE` is not `Send`/`Sync`. Fixed with manual unsafe impl (safe due to Mutex-protected access).

**"LSP diagnostics failing"**:
Bun v1.3.5 has issues on Windows. Use `cargo check` directly for verification.

**"Job assignment fails with ACCESS_DENIED"**:
Launcher may already be in a job (common in dev tools). Warning is logged but operation continues.

---

## Troubleshooting

### PTT Not Responding to Joystick

**Cause**: `gilrs` not detecting the gamepad/HOTAS device.

**Solution**: 
1. Verify the joystick is connected and recognized by the OS
2. Check that the device appears in `gilrs` enumeration (logged on startup)
3. Some HOTAS devices may need their USB mode set to "joystick" (not keyboard emulation)
4. On Linux, ensure user has permission to access `/dev/input/` devices

### "No Listener on This Frequency" Overlay

**Cause**: PTT was pressed on a radio channel with no known recipient.

**Solution**: This is expected when VAICOM state hasn't populated yet or the radio frequency has no assigned recipient. Check that VAICOM PRO is running and radio frequencies are tuned.

### Audio Clipping at Start of Phrase

**Cause**: Ring buffer pre-roll not working.

**Solution**: Verify `PREROLL_SAMPLES` is 8000 (500ms at 16kHz). Check that `on_ptt_press()` drains the ring buffer.

### Child Processes Not Dying on Crash

**Cause**: Job Object not assigned.

**Solution**: Verify `AssignProcessToJobObject` is called immediately after `spawn()`. Check for ACCESS_DENIED errors in logs.

### UAC Prompt Not Appearing

**Cause**: Missing application manifest in elevated-helper.

**Solution**: Ensure `elevated-helper/build.rs` embeds the manifest with `requireAdministrator`.

### E2E Tests Fail to Connect

**Cause**: CDP endpoint not available or app not running.

**Solution**: 
1. Use `scripts/run-e2e-launcher.ps1` which handles app lifecycle automatically
2. For direct Playwright runs, always pass `--config e2e/playwright.config.ts` so global setup runs
3. For manual runs, ensure app is started with `npm run tauri dev` before running tests
4. Verify CDP is enabled by checking `http://127.0.0.1:9222/json/version` returns JSON
5. Ensure no other process is using port 9222

---

## Related Documentation

- [Architecture Overview](../arch/overview.md) - Overall system design
- [VR Overlay Shared Memory](../ipc/vr-overlay-shmem.md) - Shared memory protocol for VR overlay atlas + layout
- [Getting Started](../getting-started.md) - Setup guide
- [Comms & Intents](../specs/comms-intents.md) - Voice command specifications

---

## Version History

| Version | Date | Changes |
|---------|------|---------|
| 0.1.0 | 2025-02-01 | Initial implementation (all 7 phases) |
| 0.1.1 | 2025-02-02 | Audio & PTT modules wired to frontend, VR overlay stubbed |
| 0.1.2 | 2025-02-03 | E2E testing with Playwright + CDP (16 tests), replaced WebDriverIO |
| 0.2.0 | 2026-02 | PTT Joystick Overhaul: multi-channel joystick PTT (gilrs), channel-aware AI, no-listener detection, settings v2 migration |
| 0.2.1 | 2026-02 | Audio tab enhancements: volume sliders, level meter, voice sample playback (Opus), voice dropdown, DCS auto-detect, PTT persistence |
| 0.2.2 | 2026-02 | State viewer modal, unified state types, E2E test runner script, expanded E2E coverage (51 tests) |

