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
  - [SteamVR Dashboard](#steamvr-dashboard)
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
|  |  +-- Audio Engine (cpal + WASAPI)                                  | |
|  |  |     +-- Device enumeration/selection                            | |
|  |  |     +-- Ring buffer with 500ms pre-roll                         | |
|  |  |     +-- Continuous capture (always-on)                          | |
|  |  +-- PTT Handler (Windows Raw Input API)                           | |
|  |  |     +-- Global input capture (works when unfocused)             | |
|  |  |     +-- Keyboard + mouse button support                         | |
|  |  +-- Process Supervisor (Windows Job Objects)                      | |
|  |  |     +-- naval-aviation-core lifecycle                           | |
|  |  |     +-- agent-service lifecycle                                 | |
|  |  |     +-- Crash-safe cleanup (KILL_ON_JOB_CLOSE)                  | |
|  |  +-- Context Bridge (WebSocket)                                    | |
|  |  |     +-- 100ms polling for DCS context                           | |
|  |  |     +-- Binary audio streaming                                  | |
|  |  +-- DCS Integration                                               | |
|  |  |     +-- Auto-detection (autoupdate.cfg parsing)                 | |
|  |  |     +-- VAICOM script installation (UAC elevation)              | |
|  |  +-- SteamVR Dashboard Overlay (OpenVR)                            | |
|  +--------------------------------------------------------------------+ |
|  +--------------------------------------------------------------------+ |
|  | WebView Frontend (React + TypeScript)                               | |
|  |  +-- Settings Panel (devices, PTT, folder selection)               | |
|  |  +-- Service Status (core + agent monitoring)                      | |
|  |  +-- DCS Script Manager                                            | |
|  |  +-- Debug Overlay (subtitle, comms_card, checklist)               | |
|  +--------------------------------------------------------------------+ |
+-------------------------------------------------------------------------+
         |                    |                    |
         | WS (Context)       | WS (Audio)         | runas
         v                    v                    v
+------------------+  +---------------------+  +------------------------+
| naval-aviation   |  |   agent-service     |  | elevated-helper        |
|     -core        |<-|   (xAI/LiveKit)     |  | (DCS script install)   |
+------------------+  +---------------------+  +------------------------+
```

### Data Flow

1. **Audio Capture**: Always-on with 500ms ring buffer
2. **PTT Detection**: Windows Raw Input API on dedicated thread
3. **Context**: Pre-cached via polling (100ms), no RTT on PTT press
4. **Streaming**: Binary WebSocket frames (33% bandwidth savings vs base64)
5. **Process Lifecycle**: Windows Job Objects ensure cleanup on crash

---

## Core Features

### System Tray & Settings

**Location**: `src-tauri/src/settings.rs`, `src-tauri/src/main.rs`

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
```

**Persistence Path**: `%APPDATA%\jarvis\settings.json`

**Tray Features**:
- Left-click: Toggle window visibility
- Right-click: Menu (Show/Hide/Quit)
- Runs minimized to tray by default

---

### Process Orchestration

**Location**: `src-tauri/src/supervisor/`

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
| `naval-aviation-core` | `target/debug/naval-aviation-core.exe` | DCS context, tools, IPC |
| `agent-service` | `agent-service/` (npm run dev) | xAI realtime voice |

**Tauri Commands**:
- `start_core()` / `stop_core()`
- `start_agent()` / `stop_agent()`
- `get_process_status()` -> `Vec<ProcessStatus>`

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

**Location**: `src-tauri/src/audio/`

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

**Tauri Commands**:
- `start_audio_capture(device_name: Option<String>)` - Start capturing from device
- `stop_audio_capture()` - Stop audio capture
- `get_audio_capture_status()` -> `AudioCaptureStatus` - Get current capture status

---

### PTT (Push-To-Talk)

**Location**: `src-tauri/src/ptt/`

Global input detection using Windows Raw Input API.

**Why Raw Input (not Hooks)?**
- Works when application is unfocused (VR-critical)
- `RIDEV_INPUTSINK` flag receives events even when DCS is fullscreen
- Less likely to trigger antivirus false positives
- No system-wide impact unlike `SetWindowsHookEx`

**Implementation** (`raw_input.rs`):
```rust
// Register for keyboard + mouse with background capture
let devices = [
    RAWINPUTDEVICE {
        usUsagePage: 0x01,  // Generic Desktop
        usUsage: 0x06,      // Keyboard
        dwFlags: RIDEV_INPUTSINK,  // Receive even when unfocused
        hwndTarget: hwnd,
    },
    // ... mouse similarly
];
```

**HOTAS Support**:
Most HOTAS setups (Thrustmaster, VKB, Virpil) allow binding buttons to keyboard keys via vendor software. For MVP, users map their preferred button to a keyboard key.

**PTT Binding** (`handler.rs`):
```rust
pub struct PttBinding {
    pub binding_type: PttBindingType,  // Keyboard or Mouse
    pub key_code: u32,                  // Virtual key code
    pub display_name: String,           // e.g., "F5", "Mouse4 (Back)"
}

pub struct PttState {
    pub is_pressed: bool,
    pub binding: Option<PttBinding>,
    pub is_listening: bool,  // True when capturing new binding
}
```

**Key Binding Capture**:
The PTT handler supports a "listening mode" for capturing new key bindings:
1. Frontend calls `start_ptt_listening()`
2. Handler sets `is_listening = true`
3. On next key/mouse press, binding is captured and stored
4. Frontend polls `poll_captured_binding()` to retrieve the captured binding
5. Frontend calls `set_ptt_binding()` to apply the new binding

**Tauri Commands**:
- `get_ptt_state()` -> `PttState` - Get current PTT state (pressed, binding, listening)
- `set_ptt_binding(binding: Option<PttBinding>)` - Set or clear PTT binding
- `start_ptt_listening()` - Enter key binding capture mode
- `stop_ptt_listening()` - Cancel key binding capture mode
- `poll_captured_binding()` -> `Option<PttBinding>` - Poll for captured binding

---

### DCS Integration

**Location**: `src-tauri/src/dcs/`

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

**Location**: `src-tauri/src/bridge/`

WebSocket connection to naval-aviation-core for context enrichment.

**Context Cache** (`context.rs`):
- Polls core every 100ms for fresh context
- Pre-cached context used on PTT press (no RTT)

```rust
pub struct ContextSnapshot {
    pub phase: String,
    pub radio: Option<RadioState>,
    pub recipients: Vec<String>,
    pub callsign: Option<String>,
    pub timestamp_ms: u64,
    // DCS-specific
    pub aircraft: Option<String>,
    pub waypoint: Option<WaypointInfo>,
    pub mission_time: Option<f64>,
}
```

**Audio Streaming** (`stream.rs`):
Binary WebSocket frames with 16-byte header:
```rust
#[repr(C, packed)]
struct AudioChunkHeader {
    magic: [u8; 4],       // "JARV"
    session_id: u32,
    sequence: u32,
    flags: u32,           // 0x01 = first, 0x02 = last
}
// Followed by PCM16 samples
```

**Latency Budget**:
| Stage | Time |
|-------|------|
| PTT Detection | <5ms |
| Buffer Drain | <10ms |
| Context Lookup | 0ms (cached) |
| **First Audio Chunk** | **<20ms** |

---

### Debug Overlay

**Location**: `src-tauri/src/overlay/`, `src/components/overlay/`

Event-driven notification system for debugging and VR reuse.

**Events** (`events.rs`):
```rust
pub enum OverlayEvent {
    ProcessStateChanged { name: String, state: ProcessState },
    DcsContextUpdated { aircraft: Option<String>, phase: Option<String> },
    AudioSessionStarted,
    AudioSessionEnded,
    PttPressed,
    PttReleased,
    Error { message: String },
}
```

**React Component** (`Overlay.tsx`):
- Auto-hiding notifications
- Smooth fade animations
- Shows process status, DCS updates, errors

---

### SteamVR Dashboard

**Location**: `src-tauri/src/vr/`

OpenVR dashboard overlay for in-headset status display.

> **Note**: VR overlay is currently **stubbed** due to LLVM 21 + autocxx incompatibility. See [VROverlay.md](design/VROverlay.md) for the recommended OpenXR API layer approach.

**Implementation Status** (`overlay.rs`):
- Currently a no-op stub implementation
- All methods return `Ok(())` immediately
- `is_available()` returns `false`
- Full implementation blocked by autocxx parsing errors with LLVM 21

**Tauri Commands**:
- `init_vr_overlay()`: No-op (returns Ok)
- `show_vr_overlay()` / `hide_vr_overlay()`: No-op (returns Ok)

**Future Implementation**:
The recommended approach is an OpenXR API Layer (C++ DLL) that injects overlay quads into DCS World's rendering pipeline. See [VROverlay.md](design/VROverlay.md) for full design.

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

### Binary WebSocket Audio Protocol

**Problem**: Base64-encoding PCM16 adds 33% bandwidth overhead.

**Solution**: Binary frames with compact header:
- 16-byte header: magic, session_id, sequence, flags
- Raw PCM16 samples follow header
- No encoding/decoding overhead

---

## API Reference

### Tauri Commands

| Command | Arguments | Returns | Description |
|---------|-----------|---------|-------------|
| `get_settings` | - | `Settings` | Load persisted settings |
| `save_settings` | `settings: Settings` | `()` | Persist settings to disk |
| `detect_dcs` | - | `DcsInfo` | Auto-detect DCS installation |
| `get_dcs_saved_games_path` | - | `Option<String>` | Find DCS Saved Games folder |
| `install_vaicom_scripts` | `dcs_root, backup_dir` | `ScriptResult` | Install VAICOM scripts (UAC) |
| `restore_dcs_scripts` | `dcs_root, backup_dir` | `ScriptResult` | Restore original scripts (UAC) |
| `get_input_devices` | - | `Vec<AudioDevice>` | List microphones |
| `get_output_devices` | - | `Vec<AudioDevice>` | List speakers |
| `start_audio_capture` | `device_name: Option<String>` | `Result<()>` | Start audio capture on device |
| `stop_audio_capture` | - | `()` | Stop audio capture |
| `get_audio_capture_status` | - | `AudioCaptureStatus` | Get capture running/PTT state |
| `get_ptt_state` | - | `PttState` | Get PTT pressed/binding/listening state |
| `set_ptt_binding` | `binding: Option<PttBinding>` | `()` | Set or clear PTT binding |
| `start_ptt_listening` | - | `()` | Enter key binding capture mode |
| `stop_ptt_listening` | - | `()` | Cancel key binding capture mode |
| `poll_captured_binding` | - | `Option<PttBinding>` | Poll for captured binding |
| `start_core` / `stop_core` | - | `Result<()>` | Manage naval-aviation-core |
| `start_agent` / `stop_agent` | - | `Result<()>` | Manage agent-service |
| `get_process_status` | - | `Vec<ProcessStatus>` | Get service status |
| `init_vr_overlay` | - | `Result<()>` | Initialize SteamVR overlay |
| `show_vr_overlay` / `hide_vr_overlay` | - | `Result<()>` | Control VR overlay visibility |
| `show_window` / `hide_window` | - | `()` | Control main window visibility |

---

## Development Guide

### Project Structure

```
launcher/
+-- src/                     # React frontend
|   +-- App.tsx              # Main application
|   +-- components/
|       +-- overlay/         # Debug overlay widgets
+-- src-tauri/               # Rust backend
    +-- src/
        +-- main.rs          # Entry point, Tauri setup
        +-- lib.rs           # Library exports
        +-- settings.rs      # Settings persistence
        +-- audio/           # Audio capture/playback
        |   +-- devices.rs   # Device enumeration
        |   +-- capture.rs   # Ring buffer capture
        +-- ptt/             # Push-to-Talk
        |   +-- handler.rs   # PTT state management
        |   +-- raw_input.rs # Windows Raw Input API
        +-- supervisor/      # Process management
        |   +-- process.rs   # Job Objects, lifecycle
        |   +-- health.rs    # Health checks
        +-- dcs/             # DCS integration
        |   +-- detect.rs    # Auto-detection
        |   +-- scripts.rs   # Script installation (UAC)
        +-- bridge/          # Core/Agent communication
        |   +-- context.rs   # Context cache
        |   +-- stream.rs    # Audio streaming
        +-- overlay/         # Debug overlay
        |   +-- events.rs    # Event system
        +-- vr/              # SteamVR integration
            +-- overlay.rs   # Dashboard overlay
```

### Key Dependencies

| Crate | Version | Purpose |
|-------|---------|---------|
| `tauri` | 2.0 | Application framework |
| `cpal` | 0.17 | Cross-platform audio |
| `ringbuf` | 0.4 | Lock-free ring buffer |
| `tokio` | 1 | Async runtime |
| `tokio-tungstenite` | 0.21 | WebSocket client |
| `windows` | 0.58 | Win32 API (Job Objects, Raw Input) |
| `parking_lot` | 0.12 | Fast synchronization primitives |

### Testing

```powershell
# Rust unit tests
cd launcher/src-tauri && cargo test

# E2E tests (requires app running)
# Terminal 1: Start the app
cd launcher && npm run tauri dev

# Terminal 2: Run Playwright tests
cd launcher && npm run test:e2e

# Or with browser visible
npm run test:e2e:headed

# Type checking
cd launcher && npm run tauri build -- --debug
```

#### E2E Testing with Playwright + CDP

The launcher uses Playwright for E2E testing, connecting to the running Tauri app via Chrome DevTools Protocol (CDP). This approach solves the Tauri 2.x + WebView2 + Windows compatibility issue where WebDriver reports `about:blank` instead of the actual app URL.

**How it works:**
1. In debug builds, the Rust code enables CDP on WebView2 via environment variable
2. Playwright connects to the running app via `chromium.connectOverCDP('http://localhost:9222')`
3. Tests interact with the real app UI and Tauri backend

**Key files:**
```
launcher/
├── src-tauri/src/main.rs      # CDP enabled via WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS
├── e2e/
│   ├── playwright.config.ts   # Playwright configuration
│   ├── global-setup.ts        # CDP endpoint setup
│   ├── fixtures.ts            # Custom tauriPage fixture
│   └── specs/
│       ├── navigation.spec.ts # Tab navigation tests (6 tests)
│       ├── services.spec.ts   # Service control tests (5 tests)
│       └── audio-ptt.spec.ts  # Audio & PTT tests (5 tests)
```

**CDP setup in Rust** (`main.rs`):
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

**Test coverage:** 16 tests covering navigation, service controls, audio device selection, and PTT binding.

### Common Issues

**"ProcessManager is not Send/Sync"**:
Windows `HANDLE` is not `Send`/`Sync`. Fixed with manual unsafe impl (safe due to Mutex-protected access).

**"LSP diagnostics failing"**:
Bun v1.3.5 has issues on Windows. Use `cargo check` directly for verification.

**"Job assignment fails with ACCESS_DENIED"**:
Launcher may already be in a job (common in dev tools). Warning is logged but operation continues.

---

## Troubleshooting

### PTT Not Working When DCS Is Focused

**Cause**: Raw Input not properly initialized.

**Solution**: Check that `RIDEV_INPUTSINK` flag is set in Raw Input registration. Verify message-only window (`HWND_MESSAGE`) is created.

### Audio Clipping at Start of Phrase

**Cause**: Ring buffer pre-roll not working.

**Solution**: Verify `PREROLL_SAMPLES` is 8000 (500ms at 16kHz). Check that `on_ptt_press()` drains the ring buffer.

### Child Processes Not Dying on Crash

**Cause**: Job Object not assigned.

**Solution**: Verify `AssignProcessToJobObject` is called immediately after `spawn()`. Check for ACCESS_DENIED errors in logs.

### UAC Prompt Not Appearing

**Cause**: Missing application manifest in elevated-helper.

**Solution**: Ensure `elevated-helper/build.rs` embeds the manifest with `requireAdministrator`.

### SteamVR Overlay Not Visible

**Cause**: OpenVR not initialized or SteamVR not running.

**Solution**: Check `init_vr_overlay()` is called after SteamVR starts. Verify OpenVR returns success.

### E2E Tests Fail to Connect

**Cause**: CDP endpoint not available or app not running.

**Solution**: 
1. Ensure app is started with `npm run tauri dev` before running tests
2. Verify CDP is enabled by checking `http://localhost:9222/json/version` returns JSON
3. Ensure no other process is using port 9222

---

## Related Documentation

- [Architecture](Architecture.md) - Overall system design
- [Getting Started](getting-started.md) - Setup guide
- [Comms & Intents](specs/comms-intents.md) - Voice command specifications

---

## Version History

| Version | Date | Changes |
|---------|------|---------|
| 0.1.0 | 2025-02-01 | Initial implementation (all 7 phases) |
| 0.1.1 | 2025-02-02 | Audio & PTT modules wired to frontend, VR overlay stubbed |
| 0.1.2 | 2025-02-03 | E2E testing with Playwright + CDP (16 tests), replaced WebDriverIO |
