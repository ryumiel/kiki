# Kiki

## KIKI Is a Keyed Interaction Kernel

Kiki is a voice-first VR companion for real-time gameplay assistance, coaching, and contextual tool execution.

It is being built to integrate deeply with the game you are playing, starting with DCS World, so it can understand the current situation, respond naturally over voice, assist with actions, and stay useful when your hands and eyes are already occupied.

## What Kiki Is

Kiki is designed to feel less like a command parser and more like a capable companion system: part wingmate, part RIO, part coach, and part tool router.

The core idea is simple: use live game context to power fast local actions, realistic radio interaction, richer conversational assistance, and VR-friendly support features.

## How It Works

Kiki is built around three layers:

- **Context In**: live telemetry, cockpit state, radio state, mission context, and surrounding system state.
- **Interaction Kernel**: routes speech and requests into the right lane for the moment.
- **Actions Out**: in-game commands, radio actions, coaching feedback, tool execution, and overlay updates.

The interaction model uses two complementary paths:

- **Fast Lane** handles time-critical, high-confidence actions with bounded local recognition and execution.
- **Smart Lane** handles richer reasoning such as coaching, explanation, phrase generation, and non-urgent tool use.

## Why It Exists

VR is immersive, but it is also demanding. In the middle of flying or operating under pressure, your hands, eyes, and attention are already busy. Kiki exists to reduce friction in those moments and make the experience feel more supported, responsive, and present.

## Current Scope

DCS World is the first target. The current repository already contains working foundations for DCS telemetry ingestion, voice and audio runtime wiring, comm automation, checklist support, desktop surfaces, and VR overlay integration while the broader companion platform continues to evolve.

## Start Here

- [docs/getting-started.md](docs/getting-started.md) for setup, run modes, and verification.
- [docs/specs/README.md](docs/specs/README.md) for product and domain specs, including interaction model, radio realism, persona boundaries, comms, and system actions.
- [docs/arch/overview.md](docs/arch/overview.md) for the current cross-module architecture.
- [docs/ipc/README.md](docs/ipc/README.md) for IPC flows and contract entry points.
- [docs/README.md](docs/README.md) for the documentation hub.
- [MAP.md](MAP.md) for the canonical "where is X?" index.
- [AGENTS.md](AGENTS.md) for contributor and agent workflow guidance.

## Development

See [AGENTS.md](AGENTS.md) for the repo entry point, commands, and documentation rules, and [CONTRIBUTING.md](CONTRIBUTING.md) for contribution policy.

## License

Private project - All rights reserved.
