# Kiki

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
| [Architecture Overview](docs/arch/overview.md) | Current cross-module architecture and runtime topology |
| [Getting Started](docs/getting-started.md) | Detailed setup and prerequisites |
| [Repository Map](MAP.md) | "Where is X?" canonical index |
| [Docs Hub](docs/README.md) | Documentation buckets, canonical entry points, and supporting references |
| [IPC Overview](docs/ipc/README.md) | IPC entry points and contract links |
| [AGENTS](AGENTS.md) | Contributor and agent entry point |
| [OpenXR Layer](openxr-layer/README.md) | OpenXR layer module build/test/install entry point |
| [Comms & Checklists](docs/specs/comms-intents.md) | Intent specifications and rubrics |
| [Roadmap](docs/roadmap/README.md) | Post-MVP development plans |

## Features

- **Voice Comms**: 12 comm intents (tanker, AWACS, ATC, carrier, wingman)
- **Checklists**: 4 checklists with telemetry-driven auto-advance
- **DCS Telemetry**: Real-time cockpit state via DCS-BIOS (25+ fields)
- **Kiki App**: Tauri-based desktop app providing VR-friendly overlays, comm cards, and checklist widget
- **System Actions**: Seat reset, overlay toggle with cooldowns and kill switch

## Learn More

The root README stays product-facing. Use these entry points when you need system shape, contracts, or contributor workflow details.

- [docs/README.md](docs/README.md) — documentation hub and bucket guide
- [docs/arch/overview.md](docs/arch/overview.md) — current cross-module architecture
- [docs/ipc/README.md](docs/ipc/README.md) — IPC flows and contract links
- [AGENTS.md](AGENTS.md) — contributor and agent entry point
- [MAP.md](MAP.md) — canonical "where is X?" index

## Development

See [AGENTS.md](AGENTS.md) for conventions and commands, and [CONTRIBUTING.md](CONTRIBUTING.md) for contribution policy.

## License

Private project - All rights reserved.
