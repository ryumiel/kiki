# Documentation

Navigation index for Kiki project documentation.

For canonical index, see [MAP.md](../MAP.md).

## Quick Links

| Document | Description |
|----------|-------------|
| [Getting Started](getting-started.md) | Prerequisites, installation, and first run |
| [Architecture Overview](arch/overview.md) | System design, modules, and data flow |
| [Agent Service Boundary](arch/agent-service-boundary.md) | Core vs Agent responsibility split |
| [Kiki Desktop](launcher/README.md) | Desktop app entry page (overview/dev/ops split) |

## Reference

| Document | Description |
|----------|-------------|
| [Comms & Checklists](specs/comms-intents.md) | Comms/checklist spec index with family split |
| [DCS Control API](dcs-references/Sim_ControlAPI.md) | Simulation Control User Scripts API |
| [Core-Agent IPC](ipc/core-agent.md) | WebSocket JSON protocol for tool execution |
| [Launcher-Agent Audio](ipc/launcher-agent-audio.md) | PTT-gated audio streaming with channel context |
| [VR Overlay Shared Memory](ipc/vr-overlay-shmem.md) | Windows named shared memory protocol (atlas + layout) |
| [DCS Backup CLI](tools/dcs-backup-cli.md) | DCS scripts backup and restore tool |

## Contracts & Schemas

The `contracts/` directory contains 20 authoritative JSON schemas defining all IPC message formats. These are the source of truth for message structure - docs should link here, not restate fields.

| Schema | Description |
|--------|-------------|
| [tool-request.schema.json](../contracts/tool-request.schema.json) | Agent-to-Core tool request |
| [tool-response.schema.json](../contracts/tool-response.schema.json) | Core-to-Agent tool response |
| [tool-contract.json](../contracts/tool-contract.json) | Tool definitions for Agent |
| [unified-state.schema.json](../contracts/unified-state.schema.json) | Unified World Model state |
| [stream-frame.schema.json](../contracts/stream-frame.schema.json) | SSE stream frame |
| [overlay-payload.schema.json](../contracts/overlay-payload.schema.json) | Overlay update payload |
| [vr-overlay-shmem.schema.json](../contracts/vr-overlay-shmem.schema.json) | VR shared memory layout |
| [intent-definition.schema.json](../contracts/intent-definition.schema.json) | Intent definition format |
| [dcs-bios-catalog.schema.json](../contracts/dcs-bios-catalog.schema.json) | DCS-BIOS catalog structure |
| [dcs-bios-delta.schema.json](../contracts/dcs-bios-delta.schema.json) | DCS-BIOS delta updates |
| [transcripts-response.schema.json](../contracts/transcripts-response.schema.json) | Transcript API response |
| [briefing-response.schema.json](../contracts/briefing-response.schema.json) | Briefing API response |
| [audio-response.schema.json](../contracts/audio-response.schema.json) | Audio response format |
| [checklists.schema.json](../contracts/checklists.schema.json) | Checklist definition schema |

See [contracts/](../contracts/) for the complete set including data files (`checklists.json`, `intents.json`, `f14-catalog.json`, etc.).

## VAICOM PRO Integration

Comprehensive documentation for VAICOM PRO integration (primary comm automation method):

| Document | Description |
|----------|-------------|
| [VAICOM Overview](vaicom/README.md) | Entry point for all VAICOM documentation |
| [Protocol & Ports](vaicom/architecture/protocol-and-ports.md) | UDP port architecture, message types |
| [Dynamic Patching](vaicom/architecture/dynamic-patching.md) | How VAICOM patches DCS scripts |
| [F-14 Proxy Device](vaicom/architecture/f14-proxy-device.md) | Device 62 proxy for Jester commands |
| [vaicom-patcher CLI](vaicom/tools/vaicom-patcher-cli.md) | Persistent patching tool |
| [Live Test Guide](vaicom/testing/live-test-guide.md) | Step-by-step testing validation |
| [Debugging Case Studies](vaicom/troubleshooting/debugging-case-studies.md) | Protocol debugging lessons |
| [Integration Report](vaicom/INTEGRATION-REPORT.md) | VAICOM integration findings |
| [Jester Deep Integration Plan](vaicom/jester-deep-integration-plan.md) | Advanced Jester AIRIO control |

## Design Documents

Feature design docs with implementation status:

| Document | Status | Description |
|----------|--------|-------------|
| [Agent Context Frames](design/AgentContextFrames.md) | Implemented | Core-produced context frames for Agent Service |
| [Audio Mixer](design/AudioMixer.md) | Implemented | Lane-based mixer for concurrent playback |
| [DCS-BIOS Catalog & Subscriptions](design/DcsBiosCatalogAndSubscriptions.md) | Implemented | Catalog, subscriptions, and change sets |
| [DCS Data Source Implementation](design/DcsDataSourceImplementation.md) | Implemented | Multi-source reconciliation strategy |
| [DCS Data Source Decisions](design/DcsDataSourceInvestigation.md) | Implemented | Durable source-selection decisions |
| [E2E Comm Flow](design/E2ECommFlow.md) | Implemented | xAI -> Agent -> Core pipeline |
| [Intent Routing & Radio Gating](design/IntentRoutingAndRadioGating.md) | Implemented | Decision summary + appendix |
| [LiveKit Voice Agent](design/LiveKitVoiceAgent.md) | Implemented | xAI Grok Realtime integration |
| [Persistent Core Loop](design/PersistentCoreLoop.md) | Implemented | Async tokio runtime |
| [System Actions](design/SystemActions.md) | Implemented | Seat reset, overlay toggle, cooldowns |
| [Unified DCS Data Plane](design/UnifiedDcsDataPlane.md) | Implemented | Agent-first unified world model |
| [VAICOM Comms Model](design/VaicomCommsModel.md) | Implemented | Radios, recipients, events model |
| [Vosk Intent Recognizer](design/VoskIntentRecognizer.md) | Implemented | Local speech recognition with grammar |
| [VR Widget Zone Layout](design/VrWidgetZoneLayout.md) | Implemented | Configurable 3x3 zone layout for VR |
| [Intent Recognition & Audio Pipeline](design/intent-audio-pipeline.md) | Review | Architecture review of speech/audio pipeline |

## Knowledge Base

Battle-tested development knowledge organized by domain:

| Document | Topics |
|----------|--------|
| [Knowledge Hub](knowledge/COMMON.md) | Index, ports, key paths, quick reference |
| [VR & Rendering](knowledge/vr-system.md) | DirectWrite/D2D, SHM protocol, OpenXR, zone layout |
| [Audio & PTT](knowledge/audio-and-ptt.md) | Mixer, resampling, xAI pipeline, joystick PTT |
| [VAICOM & DCS](knowledge/vaicom-and-dcs.md) | Protocol, mission lifecycle, DCS-BIOS, reconciliation |
| [Jester RIO](knowledge/jester-rio.md) | AIRIO protocol, Device 62, wheel sequences, radar |
| [Launcher & Toolchain](knowledge/launcher-and-toolchain.md) | Tauri 2, config registry, CI, rust-lld |

## Roadmap

| Document | Description |
|----------|-------------|
| [Roadmap](roadmap/README.md) | Completed phases, active work, planned features, known issues, future ideas |

## Archive

Historical documents preserved for reference:

| Document | Description |
|----------|-------------|
| [Archive Index](archive/README.md) | Archive navigation |
| [Project Overview](archive/ProjectOverview.md) | Original requirements and vision |
| [Implementation Plan](archive/ImplementationPlan.md) | MVP phase tracking (completed) |
| [VR Overlay](archive/VROverlay.md) | SteamVR/OpenVR research (superseded by OpenXR layer) |
| [Phase 21: DCS Lua Integration](archive/phase-21-dcs-lua-integration.md) | Original TCP-based Lua IPC |
| [Phase 22: Comm Automation](archive/phase-22-comm-automation.md) | Comm menu automation design |
| [Phase 23: Jester Integration](archive/phase-23-jester-integration.md) | Jester AIRIO integration |
| [Phase 24: Mission Context](archive/phase-24-mission-context.md) | Mission state awareness |
| [Phase 25: Message Interception](archive/phase-25-message-interception.md) | Radio message handling |

## Directory Structure

```
docs/
├── README.md                  # This file
├── getting-started.md         # Setup guide
├── kiki-desktop.md            # Desktop app entry page
├── desktop/                   # Desktop app overview/dev/ops split docs
├── arch/
│   ├── overview.md            # System architecture (living doc)
│   └── agent-service-boundary.md  # Core vs Agent boundary
├── ipc/
│   ├── README.md              # IPC overview
│   ├── core-agent.md          # Core <-> Agent WebSocket protocol
│   ├── launcher-agent-audio.md    # Launcher -> Agent audio streaming
│   └── vr-overlay-shmem.md   # VR shared memory protocol
├── design/                    # Feature design docs (all Implemented)
│   ├── AgentContextFrames.md
│   ├── AudioMixer.md
│   ├── DcsBiosCatalogAndSubscriptions.md
│   ├── DcsDataSourceImplementation.md
│   ├── DcsDataSourceInvestigation.md
│   ├── DcsDataSourceInvestigation.appendix.md
│   ├── E2ECommFlow.md
│   ├── IntentRoutingAndRadioGating.md
│   ├── IntentRoutingAndRadioGating.appendix.md
│   ├── LiveKitVoiceAgent.md
│   ├── PersistentCoreLoop.md
│   ├── SystemActions.md
│   ├── UnifiedDcsDataPlane.md
│   ├── VaicomCommsModel.md
│   ├── VoskIntentRecognizer.md
│   ├── VrWidgetZoneLayout.md
│   └── intent-audio-pipeline.md
├── specs/
│   ├── comms-intents.md       # Intent/index entry point
│   └── comms-intents/         # Family split pages
├── tools/
│   └── dcs-backup-cli.md     # DCS backup CLI docs
├── knowledge/                 # Battle-tested learnings
│   ├── COMMON.md              # Knowledge hub index
│   ├── vr-system.md           # VR & rendering knowledge
│   ├── audio-and-ptt.md       # Audio & PTT knowledge
│   ├── vaicom-and-dcs.md      # VAICOM & DCS integration
│   ├── jester-rio.md          # Jester RIO knowledge
│   └── launcher-and-toolchain.md  # Launcher & toolchain
├── roadmap/
│   └── README.md              # Living roadmap
├── vaicom/                    # VAICOM PRO integration
│   ├── README.md
│   ├── INTEGRATION-REPORT.md
│   ├── jester-deep-integration-plan.md
│   ├── architecture/
│   │   ├── protocol-and-ports.md
│   │   ├── dynamic-patching.md
│   │   └── f14-proxy-device.md
│   ├── testing/
│   │   └── live-test-guide.md
│   ├── tools/
│   │   └── vaicom-patcher-cli.md
│   └── troubleshooting/
│       └── debugging-case-studies.md
├── dcs-references/
│   └── Sim_ControlAPI.md      # DCS Control API
└── archive/
    ├── README.md
    ├── ProjectOverview.md
    ├── ImplementationPlan.md
    ├── VROverlay.md
    ├── phase-21-dcs-lua-integration.md
    ├── phase-22-comm-automation.md
    ├── phase-23-jester-integration.md
    ├── phase-24-mission-context.md
    └── phase-25-message-interception.md
```
