# Jarvis

Naval Aviation Voice Companion for DCS World (F-14 Tomcat)

## Status

**MVP Complete** — Voice-controlled comm automation, real-time DCS telemetry, checklists, and desktop overlay.

## Quick Start
- **GUI mode (recommended):** follow [Getting Started → Running the System](docs/getting-started.md#running-the-system).
- **Headless core mode:** follow [Getting Started → Running the System](docs/getting-started.md#running-the-system).
- **Prerequisites and troubleshooting:** [Getting Started](docs/getting-started.md).

## Documentation

| Document | Description |
|----------|-------------|
| [Architecture Overview](docs/arch/overview.md) | System design, modules, data flow |
| [Getting Started](docs/getting-started.md) | Detailed setup and prerequisites |
| [Repository Map](MAP.md) | "Where is X?" canonical index |
| [IPC Overview](docs/ipc/README.md) | IPC entry points and contract links |
| [OpenXR Layer](openxr-layer/README.md) | OpenXR layer module build/test/install entry point |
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

**Contracts and ports:**
- IPC and transport overview: [docs/ipc/README.md](docs/ipc/README.md)
- Authoritative message/data contracts: [contracts/](contracts/)
- Current architecture and transport role (current vs legacy): [docs/arch/overview.md](docs/arch/overview.md)

## Development

See [AGENTS.md](AGENTS.md) for conventions, commands, and contribution guidelines.

## License

Private project - All rights reserved.
