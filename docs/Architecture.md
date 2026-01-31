# Architecture

> **Status:** Living document reflecting current implementation state.
> **Last Updated:** January 2026

This document describes the architecture of the Naval Aviation Voice Companion for DCS (VR), codename "Jarvis".

---

## Overview

The system follows a **two-service architecture**:

1. **Rust Core** (`core/`) - Authoritative local service handling DCS telemetry, context management, rule evaluation, and tool execution
2. **Agent Service** (`agent-service/`) - Node/TypeScript service handling voice agent, intent recognition, and AI orchestration

```
┌─────────────────────────────────────────────────────────────────────────────┐
│                              Naval Aviation Companion                        │
├─────────────────────────────────────────────────────────────────────────────┤
│                                                                              │
│  ┌─────────────┐         WebSocket          ┌─────────────────────────────┐ │
│  │             │◄──────────────────────────►│                             │ │
│  │  Rust Core  │        JSON IPC            │     Agent Service           │ │
│  │  (Local)    │                            │     (AI/Voice)              │ │
│  │             │                            │                             │ │
│  └──────┬──────┘                            └──────────────┬──────────────┘ │
│         │                                                  │                │
│         │                                                  │                │
│         ▼                                                  ▼                │
│  ┌─────────────┐                            ┌─────────────────────────────┐ │
│  │  DCS World  │                            │  LiveKit + xAI Grok         │ │
│  │  (DCS-BIOS) │                            │  (Realtime Voice)           │ │
│  └─────────────┘                            └─────────────────────────────┘ │
│                                                                              │
└─────────────────────────────────────────────────────────────────────────────┘
```

---

## Two-Lane Behavior Model

The system uses a **two-lane architecture** to balance reliability with AI capabilities:

| Lane | Purpose | Characteristics |
|------|---------|-----------------|
| **Local Lane** | Safety/latency-critical | Deterministic, works offline, hard-realtime |
| **AI Lane** | Natural dialogue, coaching | Cloud-dependent, best-effort latency |

**Local Lane** handles:
- Checklist triggers and execution
- On-speed AOA coaching callouts
- Rate-limited warnings
- Blocked reason generation

**AI Lane** handles:
- Voice transcription (STT)
- Intent recognition and slot extraction
- Comm phrasing and grading
- Tool call decisions

---

## Rust Core (`core/`)

The core is the authoritative local service. It owns cockpit state, executes tools, and emits overlay payloads.

### Module Structure

```
core/src/
├── main.rs              # Entry point
├── context.rs           # ContextSnapshot definition
├── ingest.rs            # DCS-BIOS → ContextSnapshot conversion
├── rules.rs             # Rule engine + gating logic
├── overlay.rs           # Overlay payload generation
├── tool_bridge.rs       # Tool execution + blocked reasons
├── logging.rs           # Structured event logging
│   └── events.rs        # Event type definitions
├── contracts/           # Generated types from JSON schemas
│   ├── mod.rs
│   └── schema.rs
├── checklists/          # Checklist state machine
│   ├── mod.rs
│   └── runner.rs
├── transport/           # IPC layer
│   ├── mod.rs
│   └── ws.rs            # WebSocket server
├── sim/                 # Simulation/test harness
│   └── mod.rs
└── dcs_bios/            # DCS-BIOS protocol integration
    ├── mod.rs           # Module root + protocol constants
    ├── parser.rs        # Binary protocol parser
    ├── f14_addresses.rs # F-14B address definitions
    ├── telemetry.rs     # Value extraction + unit conversion
    ├── udp.rs           # Multicast UDP listener
    └── replay.rs        # Test replay harness
└── vaicom/            # VAICOM PRO integration
    ├── mod.rs              # VAICOM constants and main module
    ├── client.rs           # VAICOM client implementation
    ├── protocol.rs         # Protocol definitions and parsing
    ├── events.rs           # Event listener and processing
    ├── state.rs            # State listener and tracking
    ├── intents.rs          # Comm intent execution
    ├── jester.rs           # Jester command execution
    ├── radio.rs            # Radio state and frequency tracking
    ├── recipients.rs       # Recipient registry and discovery
    ├── chunks.rs           # Chunked message parsing
    ├── mock/               # Mock server for testing
    │   ├── command_receiver.rs
    │   └── state_emitter.rs
    └── live_test/          # Live test harness
        └── checks/
```

### DCS-BIOS Integration

The core receives real-time cockpit data from DCS World via the DCS-BIOS protocol.

**Protocol Details:**
- Transport: UDP multicast
- Address: `239.255.50.10:5010`
- Sync pattern: `0x55 0x55 0x55 0x55`
- Frame format: `<address:u16 LE> <length:u16 LE> <data:bytes>`

**Data Flow:**

```
DCS World                                     Naval Aviation Core
    │                                                │
    ▼                                                ▼
┌─────────────┐                              ┌─────────────────┐
│  DCS-BIOS   │──UDP multicast──────────────►│   UdpListener   │
│ Export.lua  │  239.255.50.10:5010          └────────┬────────┘
└─────────────┘                                       │
                                                      ▼
                                             ┌─────────────────┐
                                             │  DcsBiosParser  │
                                             │  (sync+frames)  │
                                             └────────┬────────┘
                                                      │
                                                      ▼
                                             ┌─────────────────┐
                                             │  F14Telemetry   │
                                             │  (25+ fields)   │
                                             └────────┬────────┘
                                                      │
                                                      ▼
                                             ┌─────────────────┐
                                             │ ContextSnapshot │
                                             │  (phase detect) │
                                             └─────────────────┘
```

**F-14B Telemetry Fields** (currently implemented):

| Category | Fields |
|----------|--------|
| Kinematics | IAS, altitude, AoA |
| Configuration | Gear (nose/left/right), flaps, hook, DLC |
| Indicators | AOA indexer (fast/on-speed/slow), warning lights |
| Fuel | Total fuel quantity |
| Landing | Weight-on-wheels (left/right), arresting hook |

### ContextSnapshot

The central state representation updated at ~10-30 Hz:

```rust
pub struct ContextSnapshot {
    // Kinematics
    pub ias_knots: f32,
    pub altitude_feet: f32,
    pub aoa_units: f32,
    
    // Configuration
    pub gear_down: bool,
    pub flaps_position: f32,
    pub hook_down: bool,
    
    // Derived state
    pub phase: FlightPhase,
    pub on_ground: bool,
    
    // Mission context
    pub carrier_callsign: Option<String>,
    pub tanker_callsign: Option<String>,
    
    // Timestamps
    pub timestamp_ms: u64,
}
```

### Rule Engine

Evaluates context against defined rules to produce:
- Checklist triggers
- Coaching callouts (rate-limited)
- Blocked reasons for automation requests

```rust
pub enum RuleOutcome {
    Allow { tool_id: String },
    Block { reason: BlockedReason, explanation: String },
    Trigger { checklist_id: String },
    Callout { message: String, priority: Priority },
}
```

### Tool Bridge

Executes allowlisted actions with full audit trail:

**Supported Tool Categories:**
- `dcs.*` - DCS comm menu automation
- `checklist.*` - Checklist control
- `system.*` - OS/app actions (seat reset, overlay toggle)

**Blocked Reasons:**
- `RADIO_NOT_SELECTED`
- `FREQ_MISMATCH`
- `RECIPIENT_NOT_AVAILABLE`
- `LOW_CONFIDENCE`
- `COOLDOWN_ACTIVE`
- `KILL_SWITCH_ENABLED`
- `INTENT_NOT_ALLOWLISTED`
- `NOT_IMPLEMENTED`

---

## Agent Service (`agent-service/`)

The agent service handles voice interaction and AI orchestration.

### Module Structure

```
agent-service/src/
├── index.ts             # Entry point
├── agent/               # AI agent logic
│   ├── intent.ts        # Intent recognition
│   ├── slots.ts         # Slot extraction (regex-based)
│   ├── grading.ts       # Comm grading rubrics
│   └── templates.ts     # Response templating
├── contracts/           # Generated TypeScript types
│   └── index.ts
├── data/                # Static definitions
│   ├── checklists.ts    # Checklist step definitions
│   └── intent-definitions.ts  # Intent catalog
├── livekit/             # LiveKit integration
│   ├── client.ts        # LiveKit Agents client
│   └── config.ts        # Configuration
├── transport/           # IPC layer
│   └── ws.ts            # WebSocket client
├── validation/          # Runtime validation
│   └── tool-schema.ts   # JSON schema validators
└── sim/                 # Simulation
    └── transcript.ts    # Transcript simulator
```

### Intent Recognition

The agent recognizes 20+ intents across categories:

| Category | Example Intents |
|----------|-----------------|
| Comms | `COMMS.TANKER_REQUEST_REFUEL`, `COMMS.BALL_CALL`, `COMMS.MARSHAL_CHECKIN` |
| Checklists | `CHECKLIST.LANDING`, `CHECKLIST.STARTUP` |
| Coaching | `COACHING.APPROACH_AOA`, `COACHING.BFM_ENERGY` |
| System | `SYSTEM.SEAT_RESET`, `SYSTEM.OVERLAY_TOGGLE` |

### Slot Extraction

Regex-based extraction of parameters from user speech:

```typescript
// Example: "Texaco, Sniper 3-1, approaching for refuel"
{
  intent: "COMMS.TANKER_REQUEST_REFUEL",
  slots: {
    recipient: "Texaco",
    callsign: "Sniper 3-1",
    action: "approaching for refuel"
  }
}
```

### LiveKit Integration

Voice agent using xAI Grok Realtime API via LiveKit:

```
User (VR headset mic)
        │
        ▼
┌───────────────────┐
│  LiveKit Room     │
│  (WebRTC)         │
└────────┬──────────┘
         │
         ▼
┌───────────────────┐
│  xAI Grok         │
│  RealtimeModel    │
│  (STT + TTS)      │
└────────┬──────────┘
         │
         ▼
┌───────────────────┐
│  Agent Service    │
│  (Intent + Tools) │
└───────────────────┘
```

---

## IPC Protocol

Core and Agent communicate via WebSocket with JSON messages.

### Message Envelope

```typescript
interface Message {
  type: "tool_request" | "tool_response" | "transcript" | "overlay";
  trace_id: string;
  timestamp_ms: number;
  payload: object;
}
```

### Tool Request/Response Flow

```
Agent Service                                 Rust Core
     │                                            │
     │  ───────── tool_request ─────────────►    │
     │  {                                         │
     │    type: "tool_request",                   │
     │    trace_id: "abc123",                     │
     │    payload: {                              │
     │      tool_id: "dcs.comm.tanker_request",   │
     │      args: { recipient: "Texaco" }         │
     │    }                                       │
     │  }                                         │
     │                                            │
     │  ◄───────── tool_response ────────────    │
     │  {                                         │
     │    type: "tool_response",                  │
     │    trace_id: "abc123",                     │
     │    payload: {                              │
     │      status: "blocked",                    │
     │      reason: "FREQ_MISMATCH",              │
     │      explanation: "Tune radio to 256.0"    │
     │    }                                       │
     │  }                                         │
     │                                            │
```

---

## Overlay System

The core emits overlay payloads for rendering on desktop or VR.

### Payload Types

```typescript
// Subtitle (voice transcription)
{ type: "subtitle", text: "Texaco, Sniper 3-1...", confidence: 0.95 }

// Comm Card (comm result with grading)
{
  type: "comm_card",
  intent: "COMMS.TANKER_REQUEST_REFUEL",
  user_line: "Texaco, Sniper 3, refuel",
  gold_line: "Texaco, Sniper 3-1, approaching for refuel",
  grade: "B",
  blocked: null
}

// Checklist Widget
{
  type: "checklist",
  checklist_id: "landing",
  current_step: 3,
  steps: [
    { text: "Gear - DOWN", status: "complete" },
    { text: "Flaps - FULL", status: "complete" },
    { text: "Hook - DOWN", status: "current" },
    { text: "DLC - ON", status: "pending" }
  ]
}

// Warning Banner
{ type: "warning", text: "ON SPEED", priority: "high" }
```

### VAICOM Integration

Jarvis integrates with **VAICOM PRO (verified for 3.0.8.1)** for advanced DCS command automation and Jester AI control.

**Protocol Details:**
- **Command Port**: `33491` (UDP) - Outbound commands to VAICOM
- **State Port**: `33492` (UDP) - Inbound cockpit/radio state from VAICOM
- **Events Port**: `44111` (UDP) - Inbound radio/message events

### Features Supported
- **Command Automation**: Voice-driven DCS comm menu execution.
- **Jester Integration**: Full AI RIO voice control for the F-14 via VAICOM AIRIO.
- **Dynamic Recipients**: Automatic discovery of tankers (including **Navy One**, **Bloodhound**, **Mauler**) and carriers.
- **Naval Assets**: Support for **Arleigh Burke-class destroyers** via dynamic recipients.
- **Protocol Compatibility**: Graceful handling of protocol updates using `#[serde(default)]` chunk parsing.

---

## Directory Structure

```
jarvis/
├── core/                    # Rust core service
│   ├── Cargo.toml
│   └── src/
│       ├── vaicom/          # VAICOM integration module
│       │   ├── mod.rs
│       │   ├── client.rs
│       │   ├── protocol.rs
│       │   └── ...
├── agent-service/           # Node/TypeScript agent
│   ├── package.json
│   └── src/
├── shared/                  # Shared contracts
│   └── schemas/             # JSON schemas
│       ├── tool-request.schema.json
│       ├── tool-response.schema.json
│       ├── overlay.schema.json
│       └── intents.json
├── docs/                    # Documentation
│   ├── Architecture.md      # This file
│   ├── getting-started.md   # Setup guide
│   ├── design/              # Feature design docs
│   ├── specs/               # Technical specifications
│   │   └── comms-intents.md
│   ├── roadmap/             # Post-MVP planning
│   ├── dcs-references/      # DCS API references
│   ├── knowledge/           # Integration knowledge base
│   └── archive/             # Historical reference
├── scripts/                 # Build/run scripts
│   └── run-ipc-smoke.ps1
├── test-data/               # Test fixtures
│   └── dcs-bios/
│       ├── dcsbios_data.json
│       └── connect-logger.py
└── AGENTS.md                # Agent instructions
```

---

## Build & Run

### Prerequisites

- Rust toolchain (MSVC on Windows)
- Node.js 18+
- DCS World with DCS-BIOS installed

### Commands

```bash
# Rust Core
cargo build -p naval-aviation-core
cargo run -p naval-aviation-core

# Agent Service
cd agent-service
npm install
npm run dev

# Validate contracts
cd agent-service
npm run validate:contracts

# IPC smoke test (Windows)
powershell -ExecutionPolicy Bypass -File scripts/run-ipc-smoke.ps1
```

### Windows Toolchain Notes

On Windows, use VS Developer Shell to avoid Git's `link.exe` conflicting with MSVC:

```powershell
$vsPath = & "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe" `
    -latest -products * -requires Microsoft.Component.MSBuild -property installationPath
& "$vsPath\Common7\Tools\Launch-VsDevShell.ps1" -Arch amd64 -HostArch amd64 -SkipAutomaticLocation
```

---

## Completed Extensions

Phases 21-25 have been implemented, extending Jarvis beyond DCS-BIOS telemetry to full DCS World integration. See [roadmap/README.md](roadmap/README.md) for details.

| Phase | Name | Description |
|-------|------|-------------|
| 21 | [DCS Lua Integration](roadmap/phase-21-dcs-lua-integration.md) | Bidirectional TCP IPC with DCS World |
| 22 | [Comm Menu Automation](roadmap/phase-22-comm-automation.md) | Voice-driven DCS comm menu execution |
| 23 | [Jester Integration](roadmap/phase-23-jester-integration.md) | Full AI RIO voice control for F-14 |
| 24 | [Mission Context](roadmap/phase-24-mission-context.md) | Dynamic recipient/frequency discovery |
| 25 | [Message Interception](roadmap/phase-25-message-interception.md) | Capture and display AI responses |

### Long-term Vision

- VR overlay via OpenXR layer
- Additional aircraft support (F/A-18C, F-16C)
- Multi-player/wingman coordination
- AI personality customization
