# Architecture

Bucket index for `docs/arch/`: system architecture and runtime topology — the shape of the system, its boundaries, and the invariants that hold across modules ([AFDS §5.3](../guidelines/documentation-standard.md)). This file lists exactly the bucket's files, alphabetically by filename. Durable decisions live in [docs/adr/](../adr/README.md), authoritative interfaces in [contracts/](../../contracts/README.md), and protocol narratives in [docs/ipc/](../ipc/README.md).

| Document | What it covers |
|---|---|
| [audio-and-ptt.md](audio-and-ptt.md) | Voice capture, resampling, and the PTT-gated path from microphone to recognition |
| [contracts.md](contracts.md) | The two TypeScript codegen pipelines, their inputs and outputs, and cross-pipeline identifiers |
| [dcs-bios-catalog-and-subscriptions.md](dcs-bios-catalog-and-subscriptions.md) | DCS-BIOS control definitions, receiver receipts and read-only cockpit metadata |
| [dcs-data-source-implementation.md](dcs-data-source-implementation.md) | Multi-source reconciliation, unit normalization, and cold-dark detection |
| [overview.md](overview.md) | High-level system shape, runtime topology, and the end-to-end data flow |
| [rio-boundary.md](rio-boundary.md) | Core/Rio authority, session lifecycle, Memory storage and lookup, provider boundary and intended Rio-owned native-client topology |
| [system-actions-flow.md](system-actions-flow.md) | Runtime flow, config surfaces, and integration points for system actions |
| [ui-observability.md](ui-observability.md) | Pilot-facing feedback surfaces and how their signals correlate with tool dispatch and outcomes |
| [unified-dcs-data-plane.md](unified-dcs-data-plane.md) | The world model reconciling DCS-BIOS, VAICOM, and DCS Lua, and how it is published |
| [vaicom-comms-model.md](vaicom-comms-model.md) | The radios, recipients, and events that `COMMS.*` intents route against |
| [vr-system.md](vr-system.md) | The VR overlay's HUD widgets and how the compositor renders them |
