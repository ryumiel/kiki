# Post-MVP Roadmap

> **Status:** Planning phase. Phases 21-25 extend Jarvis beyond DCS-BIOS telemetry to full DCS World integration.

## Vision

Transform Jarvis from a telemetry-driven companion to a fully integrated DCS voice assistant:

- **Bidirectional DCS control** via Lua scripting
- **Voice-driven comm menu automation** for radio calls
- **Jester AI RIO control** for F-14 back-seater operations
- **Dynamic mission awareness** with recipient/frequency discovery
- **Game message interception** to hear AI responses

## Phase Overview

| Phase | Name | Description | Priority | Status |
|-------|------|-------------|----------|--------|
| 21 | [DCS Lua Integration](phase-21-dcs-lua-integration.md) | Bidirectional TCP IPC with DCS | Critical | **Implemented** |
| 22 | [Comm Menu Automation](phase-22-comm-automation.md) | Send commands to DCS comm system | High | **Implemented** |
| 23 | [Jester Integration](phase-23-jester-integration.md) | Full AI RIO voice control | High | **Implemented** |
| 24 | [Mission Context](phase-24-mission-context.md) | Briefing, recipients, frequencies | Medium | **Implemented** |
| 25 | [Message Interception](phase-25-message-interception.md) | Capture AI/game responses | Medium | **Implemented** |

## Recommended Implementation Order

```
Phase 21: DCS Lua Integration (Foundation)
    │
    ├──► Phase 23: Jester Integration (High user value)
    │
    ├──► Phase 22: Comm Menu Automation
    │         │
    │         └──► Phase 25: Message Interception
    │
    └──► Phase 24: Mission Context
```

**Rationale:**
1. **Phase 21 first** — Required foundation for all DCS Lua interactions
2. **Phase 23 next** — Highest user-visible value for F-14 pilots, simpler than comm automation
3. **Phase 22 then** — Builds on patterns established in Phase 23
4. **Phase 24** — Enhances Phase 22/23 with dynamic mission data
5. **Phase 25 last** — Polishes the experience with response feedback

## Architecture Evolution

Current MVP architecture:

```
┌─────────────┐       DCS-BIOS        ┌─────────────────┐
│  DCS World  │──────(UDP read-only)──►│   Rust Core     │
└─────────────┘                        └────────┬────────┘
                                                │
                                                ▼
                                       ┌─────────────────┐
                                       │  Agent Service  │
                                       └─────────────────┘
```

Post-MVP architecture with VAICOM PRO (3.0.8.1+) integration:

```
┌─────────────┐       DCS-BIOS        ┌─────────────────┐
│  DCS World  │──────(UDP read-only)──►│                 │
│             │                        │   Rust Core     │
│  VAICOM PRO │◄─────(UDP/Filesystem)──►│                 │
│             │                        │                 │
└─────────────┘                        └────────┬────────┘
      │                                         │
      ▼                                         ▼
┌─────────────┐                        ┌─────────────────┐
│ Comm Menus  │                        │  Agent Service  │
│ Jester AI   │                        └─────────────────┘
│ Radio State │
└─────────────┘
```

## Key Technical Decisions

| Decision | Choice | Rationale |
|----------|--------|-----------|
| IPC Transport | VAICOM PRO (3.0.8.1+) | Replaces custom TCP hooks for better compatibility and stability |
| Message Format | JSON | Consistent with existing core ↔ agent protocol |
| Lua Location | N/A | No longer requires custom Lua hooks (Legacy hooks preserved in `scripts/dcs/deprecated/`) |
| Jester Control | VAICOM AIRIO | Industry standard for Jester integration |

## Reference

Patterns derived from [VAICOM Community](https://github.com/Penecruz/VAICOM-Community) analysis:

- **LuaSocket** for network communication
- **GetDevice():performClickableAction()** for cockpit control
- **Recipient Discovery**: System knows available tankers (including Navy One, Bloodhound, Mauler) and AWACS from mission.
- **Naval Support**: Arleigh Burke-class destroyers supported via dynamic recipients.
- **Message hooks** for AI response interception

## Success Criteria

| Milestone | Description |
|-----------|-------------|
| **Lua Bridge Working** | Core can send command → DCS executes → Core receives confirmation |
| **Jester Voice Control** | "Jester, lock target" → Radar STT lock executed |
| **Comm Automation** | "Texaco, Sniper 3, refuel" → DCS comm menu activated |
| **Dynamic Recipients** | System knows available tankers/AWACS from mission |
| **AI Response Display** | ATC/AWACS responses appear as subtitles |

## Getting Started (Implementation)

When ready to implement, start with Phase 21:

1. Create `scripts/dcs/JarvisExport.lua`
2. Add `core/src/dcs_lua/` module
3. Implement TCP listener in Core runtime
4. Test round-trip: Core → Lua → Core

See [Phase 21: DCS Lua Integration](phase-21-dcs-lua-integration.md) for full design.
