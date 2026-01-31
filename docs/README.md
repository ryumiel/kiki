# Documentation

Navigation index for Jarvis project documentation.

## Quick Links

| Document | Description |
|----------|-------------|
| [Getting Started](getting-started.md) | Prerequisites, installation, and first run |
| [Architecture](Architecture.md) | System design, modules, and data flow |

## Reference

| Document | Description |
|----------|-------------|
| [Comms & Checklists](specs/comms-intents.md) | Comm intent specs, slots, rubrics, checklists |
| [DCS Control API](dcs-references/Sim_ControlAPI.md) | Simulation Control User Scripts API |

## Design Documents

Detailed design docs for major features (created during MVP development):

| Document | Phase | Description |
|----------|-------|-------------|
| [Persistent Core Loop](design/PersistentCoreLoop.md) | 20 | Async runtime with tokio |
| [System Actions](design/SystemActions.md) | 19 | Seat reset, overlay toggle, cooldowns |
| [Desktop Overlay](design/DesktopOverlay.md) | 18 | Electron + React overlay |
| [E2E Comm Flow](design/E2ECommFlow.md) | 17 | xAI → Agent → Core pipeline |
| [LiveKit Voice Agent](design/LiveKitVoiceAgent.md) | 16 | xAI Grok Realtime integration |

## Roadmap

Post-MVP development planning:

| Document | Description |
|----------|-------------|
| [Roadmap Overview](roadmap/README.md) | Post-MVP phases and priorities |
| [Phase 21: DCS Lua Integration](roadmap/phase-21-dcs-lua-integration.md) | Bidirectional Lua IPC |
| [Phase 22: Comm Automation](roadmap/phase-22-comm-automation.md) | DCS comm menu control |
| [Phase 23: Jester Integration](roadmap/phase-23-jester-integration.md) | AI RIO voice control |
| [Phase 24: Mission Context](roadmap/phase-24-mission-context.md) | Briefing and recipient discovery |
| [Phase 25: Message Interception](roadmap/phase-25-message-interception.md) | Game message hooks |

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
├── Architecture.md        # System design (living doc)
├── design/                # Feature design docs
│   ├── DesktopOverlay.md
│   ├── E2ECommFlow.md
│   ├── LiveKitVoiceAgent.md
│   ├── PersistentCoreLoop.md
│   └── SystemActions.md
├── specs/                 # Technical specifications
│   └── comms-intents.md
├── roadmap/               # Post-MVP planning
│   ├── README.md
│   └── phase-*.md
├── dcs-references/      # DCS API references
├── knowledge/           # Integration knowledge base
└── archive/               # Historical reference
    ├── ProjectOverview.md
    └── ImplementationPlan.md
```
