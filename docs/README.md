# Documentation

Navigation index for Jarvis project documentation.

For canonical index, see [MAP.md](../MAP.md).

## Quick Links

| Document | Description |
|----------|-------------|
| [Getting Started](getting-started.md) | Prerequisites, installation, and first run |
| [Architecture Overview](arch/overview.md) | System design, modules, and data flow |
| [Jarvis Launcher](jarvis-launcher.md) | Tauri 2.0 desktop application (replaces Electron overlay) |

## Reference

| Document | Description |
|----------|-------------|
| [Comms & Checklists](specs/comms-intents.md) | Comm intent specs, slots, rubrics, checklists |
| [DCS Control API](dcs-references/Sim_ControlAPI.md) | Simulation Control User Scripts API |
| [Core-Agent IPC](ipc/core-agent.md) | WebSocket JSON protocol for tool execution |
| [Launcher-Agent Audio](ipc/launcher-agent-audio.md) | PTT-gated audio streaming with channel context |
| [VR Overlay Shared Memory](ipc/vr-overlay-shmem.md) | Windows named shared memory protocol (atlas + layout) |

## VAICOM PRO Integration

Comprehensive documentation for VAICOM PRO integration (primary comm automation method):

| Document | Description |
|----------|-------------|
| [VAICOM Overview](vaicom/README.md) | Entry point for all VAICOM documentation |
| [Protocol & Ports](vaicom/architecture/protocol-and-ports.md) | UDP port architecture, message types |
| [Dynamic Patching](vaicom/architecture/dynamic-patching.md) | How VAICOM patches DCS scripts |
| [vaicom-patcher CLI](vaicom/tools/vaicom-patcher-cli.md) | Persistent patching tool |
| [Live Test Guide](vaicom/testing/live-test-guide.md) | Step-by-step testing validation |
| [Debugging Case Studies](vaicom/troubleshooting/debugging-case-studies.md) | Protocol debugging lessons |

## Design Documents

Detailed design docs for major features (created during MVP development):

| Document | Phase | Description |
|----------|-------|-------------|
| [VR Widget Zone Layout](design/VrWidgetZoneLayout.md) | Post-MVP | Configurable 3x3 zone layout for VR widgets |
| [VR Overlay](design/VROverlay.md) | Post-MVP | OpenXR API layer for VR overlay (research complete) |
| [Intent Routing & Radio Gating](design/IntentRoutingAndRadioGating.md) | Phase 1 | Unified radio selection and frequency gating |

| [Persistent Core Loop](design/PersistentCoreLoop.md) | 20 | Async runtime with tokio |
| [Audio Mixer](design/AudioMixer.md) | Post-MVP | Lane-based mixer for concurrent playback |
| [System Actions](design/SystemActions.md) | 19 | Seat reset, overlay toggle, cooldowns |
| [E2E Comm Flow](design/E2ECommFlow.md) | 17 | xAI → Agent → Core pipeline |
| [LiveKit Voice Agent](design/LiveKitVoiceAgent.md) | 16 | xAI Grok Realtime integration |

## Roadmap

Post-MVP development planning:

| Document | Description |
|----------|-------------|
| [Roadmap Overview](roadmap/README.md) | Post-MVP phases and priorities |
| [Phase 21: DCS Lua Integration](roadmap/README.md) | Bidirectional Lua IPC |
| [Phase 22: Comm Automation](roadmap/README.md) | DCS comm menu control |
| [Phase 23: Jester Integration](roadmap/README.md) | AI RIO voice control |
| [Phase 24: Mission Context](roadmap/README.md) | Briefing and recipient discovery |
| [Phase 25: Message Interception](roadmap/README.md) | Game message hooks |

## Archive

Historical documents from MVP development:

| Document | Description |
|----------|-------------|
| [Project Overview](archive/ProjectOverview.md) | Original requirements and vision |
| [Implementation Plan](archive/ImplementationPlan.md) | MVP phase tracking (completed) |

## Directory Structure

```
docs/
├── README.md              # This file
├── getting-started.md     # Setup guide
├── arch/
│   └── overview.md        # System architecture (living doc)
├── jarvis-launcher.md     # Tauri 2.0 launcher documentation
├── ipc/                   # Inter-process communication docs
│   ├── README.md          # IPC entry point
│   ├── core-agent.md      # Core <-> Agent WebSocket protocol
│   └── launcher-agent-audio.md  # Launcher -> Agent audio streaming
├── design/                # Feature design docs
│   ├── VrWidgetZoneLayout.md
│   ├── VROverlay.md

│   ├── E2ECommFlow.md
│   ├── LiveKitVoiceAgent.md
│   ├── PersistentCoreLoop.md
│   └── SystemActions.md
├── specs/                 # Technical specifications
│   └── comms-intents.md
├── vaicom/                # VAICOM PRO integration docs
│   ├── README.md          # Entry point
│   ├── architecture/      # Protocol and patching docs
│   ├── tools/             # CLI tool documentation
│   ├── testing/           # Live testing guides
│   └── troubleshooting/   # Debugging case studies
├── roadmap/               # Post-MVP planning
│   ├── README.md
│   └── phase-*.md
├── dcs-references/        # DCS API references
├── knowledge/             # Integration knowledge base
└── archive/               # Historical reference
    ├── ProjectOverview.md
    └── ImplementationPlan.md
```
