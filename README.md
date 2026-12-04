# Kiki

Kiki is a personally maintained reference implementation and technology demonstrator
for AI interaction architecture. It explores how an assistant can use events from
a running application to interpret a spoken request and give feedback while the
user's hands and eyes are occupied. DCS World and Windows OpenXR are its current
simulation and VR environments.

## What runs today

The Rust runtime ingests DCS-BIOS cockpit telemetry and maintains state for the
F-14 simulation. The desktop Frontend presents conversations, DCS Integration owns
flight-runtime configuration, and the Go Rio service handles voice sessions.
A headless host can run the Core without the desktop interface. The Windows VR
overlay consumes updates from the local runtime.

For a first run on Windows or macOS, use [isolated deterministic Rio](kiki-rio/README.md#isolated-deterministic-rio).
It binds to loopback and returns fixed audio for completed conversation input.
This exercises the service without DCS, a headset, a microphone or a cloud account.
Live simulator, headset and provider behavior require their own verification.
See [getting started](docs/getting-started.md) for build dependencies, platform
coverage and device-specific setup.

Kiki is experimental. The longer-term research direction is a perception-driven,
event-driven and context-aware assistant. Cameras, wearables and AI glasses are
future research topics. Interfaces and platform coverage can change during development.

## Development

- [Architecture overview](docs/arch/overview.md) explains how Core, Rio and the clients communicate.
- [Documentation hub](docs/README.md) and [repository map](MAP.md) locate specifications, contracts and module guides.
- [Contributing](CONTRIBUTING.md) covers maintainer decisions, contribution terms and review. [Workflow](WORKFLOW.md) explains how to work from an issue through merge.

## License

Original Kiki work that its contributors have authority to license is available
under the [Apache License 2.0](LICENSE). External code, models, binaries,
recordings and artwork retain their own terms. See the [third-party notices](third_party/NOTICES.md).
