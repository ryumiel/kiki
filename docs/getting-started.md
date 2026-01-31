# Getting Started

Complete setup guide for running Jarvis - Naval Aviation Voice Companion.

## Prerequisites

### Required Software

| Software | Version | Purpose |
|----------|---------|---------|
| [DCS World](https://www.digitalcombatsimulator.com/) | Latest | Flight simulator |
| [DCS-BIOS](https://github.com/DCS-Skunkworks/dcs-bios) | Latest | Cockpit telemetry export |
| [Node.js](https://nodejs.org/) | 18+ | Agent service runtime |
| [Rust](https://rustup.rs/) | Latest stable | Core service build |

### Windows-Specific Requirements

On Windows, you need **MSVC build tools** for Rust compilation:

1. Install [Visual Studio Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/)
2. Select "Desktop development with C++" workload
3. Use VS Developer Shell for Rust builds (avoids Git's `link.exe` conflict)

**Launch VS Developer Shell:**

```powershell
$vsPath = & "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe" `
    -latest -products * -requires Microsoft.Component.MSBuild -property installationPath
& "$vsPath\Common7\Tools\Launch-VsDevShell.ps1" -Arch amd64 -HostArch amd64 -SkipAutomaticLocation
```

### DCS-BIOS Setup

1. Download and install DCS-BIOS from the [GitHub releases](https://github.com/DCS-Skunkworks/dcs-bios/releases)
2. Run the installer or manually copy to `%USERPROFILE%\Saved Games\DCS\Scripts\DCS-BIOS\`
3. Add the following to your `Export.lua`:

```lua
dofile(lfs.writedir()..[[Scripts\DCS-BIOS\BIOS.lua]])
```

4. Verify DCS-BIOS is working:
   - Start DCS World
   - Load a mission with F-14B
   - Check that UDP multicast is active on `239.255.50.10:5010`

---

## VAICOM PRO Setup

Jarvis integrates with **VAICOM PRO** (verified for 3.0.8.1+) for voice-driven DCS comm automation and Jester AI control.

### Prerequisites
- [VAICOM PRO](https://www.vaicompro.com/) installed and licensed
- DCS World with VAICOM PRO plugin enabled
- Network ports available: 33491, 33492, 44111

### Port Configuration
VAICOM PRO uses three UDP ports for communication:

| Port | Direction | Purpose |
|------|-----------|---------|
| 33491 | Outbound | Send commands to VAICOM PRO |
| 33492 | Inbound | Receive cockpit/radio state |
| 44111 | Inbound | Receive radio/message events |

### VAICOM PRO Settings
1. Open VAICOM PRO in DCS
2. Ensure "External Integration" is enabled
3. Verify ports match the above configuration
4. Test with: `cargo test -p naval-aviation-core vaicom`

### Troubleshooting
- **Port conflicts**: Ensure no other applications use ports 33491-33492, 44111
- **Firewall**: Allow DCS and Jarvis through Windows Firewall
- **VAICOM version**: Use 3.0.8.1 or later for best compatibility

---


## Installation

### 1. Clone the Repository

```bash
git clone https://github.com/your-org/jarvis.git
cd jarvis
```

### 2. Install Dependencies

```bash
# Agent service
cd agent-service
npm install

# Desktop overlay
cd ../desktop-overlay
npm install
```

### 3. Build the Core

```bash
# From VS Developer Shell on Windows
cd core
cargo build --release
```

### 4. Configure Environment

Create a `.env` file in the project root:

```bash
# xAI API key for voice agent
XAI_API_KEY=your_xai_api_key_here

# Optional: LiveKit configuration
LIVEKIT_URL=wss://your-livekit-server.com
LIVEKIT_API_KEY=your_api_key
LIVEKIT_API_SECRET=your_api_secret
```

### Legacy Lua Hooks (Deprecated)

The original Jarvis Lua hooks are now deprecated but remain available for specific legacy use cases.

1. Run the installation script with the `-LegacyLua` switch:
   ```powershell
   powershell -ExecutionPolicy Bypass -File scripts/install-dcs-scripts.ps1 -LegacyLua
   ```
2. Follow the instructions printed by the script to update your `Export.lua`.

---

## Running the System

Start all three services in separate terminals:

### Terminal 1: Core Service

```bash
# Use VS Developer Shell on Windows
cargo run -p naval-aviation-core
```

**Expected output:**
```
[INFO] Naval Aviation Core starting...
[INFO] DCS-BIOS listener bound to 239.255.50.10:5010
[INFO] WebSocket server listening on ws://127.0.0.1:9000
[INFO] Waiting for agent connection...
```

### Terminal 2: Agent Service

```bash
cd agent-service
npm run dev
```

**Expected output:**
```
[INFO] Agent service starting...
[INFO] Connecting to core at ws://127.0.0.1:9000
[INFO] Connected to core
[INFO] xAI Realtime client initializing...
```

### Terminal 3: Desktop Overlay

```bash
cd desktop-overlay
npm run electron:dev
```

**Expected output:**
- Transparent overlay window appears
- System tray icon for show/hide toggle

---

## Verification

### 1. Check IPC Connection

Run the IPC smoke test:

```powershell
powershell -ExecutionPolicy Bypass -File scripts/run-ipc-smoke.ps1
```

### 2. Test with DCS World

1. Start DCS World
2. Load a mission with F-14B Tomcat
3. Verify telemetry in core logs:

```
[INFO] DCS-BIOS frame received: 128 bytes
[INFO] Telemetry update: IAS=245kt, ALT=15000ft, AOA=8.2
```

### 3. Test Voice Commands

With xAI configured, try these voice commands:

| Command | Expected Result |
|---------|-----------------|
| "Landing checklist" | Checklist widget appears |
| "Reset seat position" | F12 key sent to reset VR view |
| "Texaco, Sniper 3, approaching for refuel" | Comm card with grading |

---

## Troubleshooting

### Rust Build Fails

**Symptom:** `link.exe` errors or missing MSVC tools

**Fix:** Use VS Developer Shell (see Windows-Specific Requirements above)

### DCS-BIOS Not Receiving Data

**Symptom:** Core shows no telemetry updates

**Checklist:**
1. Is DCS-BIOS installed correctly?
2. Is `Export.lua` loading the BIOS script?
3. Is firewall blocking UDP multicast?
4. Try: `netstat -an | findstr 5010`

### Agent Can't Connect to Core

**Symptom:** "Connection refused" errors

**Checklist:**
1. Is core running and listening on port 9000?
2. Check firewall rules for localhost WebSocket
3. Try: `curl http://127.0.0.1:9000/health`

### Overlay Not Visible

**Symptom:** Electron window doesn't appear or is behind other windows

**Checklist:**
1. Check system tray for Jarvis icon
2. Click tray icon to toggle visibility
3. Verify overlay is set to "always on top"

---

## Development

### Running Tests

```bash
# Rust core tests (use VS Dev Shell on Windows)
powershell -ExecutionPolicy Bypass -File scripts/run-tests.ps1

# Agent service tests
cd agent-service && npm test
```

### Validating Contracts

```bash
cd agent-service
npm run validate:contracts
```

### Project Structure

```
jarvis/
├── core/               # Rust core service
├── agent-service/      # Node/TypeScript agent
├── desktop-overlay/    # Electron overlay app
├── shared/             # JSON schemas and contracts
├── scripts/            # Build and run scripts
├── test-data/          # Test fixtures
└── docs/               # Documentation
```

---

## Next Steps

- Read the [Architecture](Architecture.md) doc for system design details
- Check [Comms & Checklists](specs/comms-intents.md) for intent specifications
- See [Roadmap](roadmap/README.md) for upcoming features
