# Jarvis

Naval Aviation Voice Companion for DCS World (F-14 Tomcat)

## Status

**MVP Complete** — Voice-controlled comm automation, real-time DCS telemetry, checklists, and desktop overlay.

## Quick Start

```bash
# Terminal 1: Core (use VS Dev Shell on Windows)
cargo run -p naval-aviation-core

# Terminal 2: Agent Service
cd agent-service && npm install && npm run dev

# Terminal 3: Desktop Overlay
cd desktop-overlay && npm install && npm run electron:dev
```

**Prerequisites:** DCS World + DCS-BIOS, Node.js 18+, Rust toolchain (MSVC on Windows)

## Documentation

| Document | Description |
|----------|-------------|
| [Architecture](docs/Architecture.md) | System design, modules, data flow |
| [Getting Started](docs/getting-started.md) | Detailed setup and prerequisites |
| [Comms & Checklists](docs/specs/comms-intents.md) | Intent specifications and rubrics |
| [Roadmap](docs/roadmap/README.md) | Post-MVP development plans |

## Features

- **Voice Comms**: 12 comm intents (tanker, AWACS, ATC, carrier, wingman)
- **Checklists**: 4 checklists with telemetry-driven auto-advance
- **DCS Telemetry**: Real-time cockpit state via DCS-BIOS (25+ fields)
- **Desktop Overlay**: VR-friendly subtitles, comm cards, checklist widget
- **System Actions**: Seat reset, overlay toggle with cooldowns and kill switch

## Architecture

```
┌─────────────────┐       WebSocket       ┌─────────────────────┐
│   Rust Core     │◄────────────────────►│   Agent Service     │
│   (Local)       │       JSON IPC        │   (Node/TypeScript) │
└────────┬────────┘                       └──────────┬──────────┘
         │                                           │
         ▼                                           ▼
┌─────────────────┐                       ┌─────────────────────┐
│   DCS World     │                       │   xAI Grok          │
│   (DCS-BIOS)    │                       │   (Realtime Voice)  │
└─────────────────┘                       └─────────────────────┘
```

## Development

See [AGENTS.md](AGENTS.md) for conventions, commands, and contribution guidelines.

## License

Private project - All rights reserved.
