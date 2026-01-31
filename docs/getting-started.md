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

The project uses `rust-lld` linker (configured in `.cargo/config.toml`), so **no VS Developer Shell is required**. You can build from any terminal:

```powershell
cargo build -p naval-aviation-core
```

**Note**: MSVC build tools are still required for the Rust toolchain, but the `link.exe` conflict is avoided by using `rust-lld`.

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

Jarvis integrates with DCS World via [VAICOM PRO](https://www.vaicompro.com/) (version 3.0.8.1+).

### Prerequisites
- DCS World installed and configured
- VAICOM PRO 3.0.8.1 or later installed
- DCS-BIOS export script installed (for telemetry)

### Port Configuration
VAICOM PRO uses three UDP ports:
- **33491 (Command)**: Send commands to VAICOM
- **33492 (State)**: Receive mission state updates
- **44111 (Events)**: Receive radio/message events

Ensure these ports are available and not blocked by firewall.

### Configuration
1. Install VAICOM PRO in DCS
2. Launch DCS World
3. Launch Jarvis Core and Agent Service
4. Jarvis will automatically connect to VAICOM

For detailed integration information, see [Common Knowledge](knowledge/COMMON.md).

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
# Works from any terminal (uses rust-lld linker)
cargo build -p naval-aviation-core --release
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

**Symptom:** `link.exe` errors

**Fix:** The project uses `rust-lld` linker, which should avoid this. If issues persist, check `.cargo/config.toml` exists with the linker configuration.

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
# Rust core tests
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
