# Jarvis

Naval Aviation Voice Companion for DCS World (F-14 Tomcat)

## Status

**MVP Complete** — Voice-controlled comm automation, real-time DCS telemetry, checklists, and desktop overlay.

## Quick Start

```bash
# Terminal 1: Agent Service (AI/Voice Orchestration)
cd agent-service && npm install && npm run dev

# Terminal 2: Jarvis App (GUI with integrated Core)
cd launcher && npm install && npm run tauri dev
```

**Prerequisites:** DCS World + DCS-BIOS, Node.js 18+, Rust toolchain (Linux or Windows). Native Linux builds are supported for all core components.

## Documentation

| Document | Description |
|----------|-------------|
| [Architecture Overview](docs/arch/overview.md) | System design, modules, data flow |
| [Getting Started](docs/getting-started.md) | Detailed setup and prerequisites |
| [Comms & Checklists](docs/specs/comms-intents.md) | Intent specifications and rubrics |
| [Roadmap](docs/roadmap/README.md) | Post-MVP development plans |

## Features

- **Voice Comms**: 12 comm intents (tanker, AWACS, ATC, carrier, wingman)
- **Checklists**: 4 checklists with telemetry-driven auto-advance
- **DCS Telemetry**: Real-time cockpit state via DCS-BIOS (25+ fields)
- **Jarvis App**: Tauri-based desktop app providing VR-friendly overlays, comm cards, and checklist widget
- **System Actions**: Seat reset, overlay toggle with cooldowns and kill switch

## Architecture

```
┌───────────────────────────┐  WebSocket :7200     ┌─────────────────────┐
│       Jarvis App          │◄────────────────────►│   Agent Service     │
│  (Tauri + Core Library)   │  JSON IPC / Audio    │   (Node/TypeScript) │
└─────────────┬─────────────┘      :8080           └──────────┬──────────┘
              │                                                │
              ▼                                                ▼
┌───────────────────────────┐                       ┌─────────────────────┐
│       DCS World           │                       │   xAI Grok          │
│       (DCS-BIOS)          │                       │   (Realtime Voice)  │
└───────────────────────────┘                       └─────────────────────┘
```

**Data paths / ports (high level):**
- Core ↔ Agent: WebSocket `7200` (IPC), plus audio streaming `8080` (Launcher → Agent)
- DCS → Core: DCS-BIOS UDP multicast `239.255.50.10:5010`
- DCS ↔ Core (optional): DCS Lua TCP `44100` (Core connects as TCP client; command control over this channel is legacy in current `vaicom_mode`)
- DCS ↔ Core (current comm/Jester): VAICOM PRO UDP `33491/33492/44111`

## Development

See [AGENTS.md](AGENTS.md) for conventions, commands, and contribution guidelines.

## License

Private project - All rights reserved.
