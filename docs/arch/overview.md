# System Architecture Overview

> **Status:** Living document reflecting current implementation state.
> **Last Updated:** February 2026 (Migration to `/docs/arch/`)

This document describes the high-level architecture of the Naval Aviation Voice Companion for DCS (VR), codename "Jarvis".

---

## System Overview

The system follows a **Library + wrappers architecture** with a separate AI orchestration service:

1. **Unified Core Library** (`src/`) - Authoritative local logic handling DCS telemetry, context management, rule evaluation, and tool execution.
   - Wrapped by **Jarvis App** (Tauri GUI in `src/ui-desktop/`).
   - Wrapped by **Headless CLI** (binary in `src/cli/`).
2. **Agent Service** (`agent-service/`) - Node/TypeScript service handling voice agent, intent recognition, and AI orchestration.

```
┌─────────────────────────────────────────────────────────────────────────────┐
│                              Jarvis App (Tauri)                             │
│  ┌───────────────────────────────────────────────────────────────────────┐  │
│  │                            Core Library                               │  │
│  │   (DCS-BIOS, VAICOM, Context, Rules, Checklists, CoreRuntime)         │  │
│  └───────────────────▲──────────────────────────────────────▲────────────┘  │
│                      │                                      │               │
│  ┌───────────────────┴──────────────────────────────────────┘               │
│  │  PTT Subsystem (gilrs joystick → channel resolution → audio streaming)  │
│  └───────────────────┬─────────────────────────────────────────────────────┘│
└──────────────────────┼──────────────────────────────────────┼───────────────┘
                       │                                      │
              WebSocket (JSON IPC :7200)             UDP Multicast
              WebSocket (Audio :8080)                         │
                       │                                      │
                       ▼                                      ▼
┌─────────────────────────────┐               ┌─────────────────────────────┐
│     Agent Service           │               │        DCS World            │
│     (AI/Voice)              │               │        (DCS-BIOS)           │
└──────────────┬──────────────┘               └─────────────────────────────┘
               │
               ▼
┌─────────────────────────────┐
│    LiveKit + xAI Grok       │
│    (Realtime Voice)         │
└─────────────────────────────┘
```

---

## Two-Lane Behavior Model

The system uses a **two-lane architecture** to balance reliability with AI capabilities. The **CoreRuntime** (integrated into the Jarvis App) handles the Local Lane, while the **Agent Service** handles the AI Lane.

| Lane | Purpose | Characteristics |
|------|---------|-----------------|
| **Local Lane** | Safety/latency-critical | Deterministic, works offline, hard-realtime |
| **AI Lane** | Natural dialogue, coaching | Cloud-dependent, best-effort latency |

**Local Lane** (Core Library) handles:
- Checklist triggers and execution
- On-speed AOA coaching callouts
- Rate-limited warnings
- Blocked reason generation

**AI Lane** (Agent Service) handles:
- Voice transcription (STT)
- Intent recognition and slot extraction
- Comm phrasing and grading
- Tool call decisions

---

## Data Flow

```
DCS World                                     Jarvis App (Core Library)
    │                                                │
    ▼                                                ▼
┌─────────────┐                              ┌─────────────────┐
│  DCS-BIOS   │──UDP multicast──────────────►│   UdpListener   │
│  Export.lua  │  239.255.50.10:5010          └────────┬────────┘
│             │                                       │
└─────────────┘                                       ▼
                                               ┌─────────────────┐
                                               │  DcsBiosParser  │
                                               │  (sync+frames)  │
                                               └────────┬────────┘
                                                        │
                                                        ▼
                                               ┌─────────────────┐
                                               │  ContextSnapshot │
                                               │  (phase detect) │
                                               └─────────────────┘
```

---

## Authoritative Resources

- **Communication Protocol**: See [IPC Documentation](../ipc/core-agent.md) for WebSocket and JSON schema details.
- **Audio Streaming**: See [Launcher-Agent Audio](../ipc/launcher-agent-audio.md) for PTT-gated audio streaming with channel context.
- **Authoritative Contracts**: All message fields are defined in [contracts/](../../contracts/). **Do not restate schema fields here.**
- **VAICOM Integration**: Detailed protocol and integration notes are in [docs/vaicom/README.md](../vaicom/README.md).
- **Core WebSocket Port**: The canonical port for Core is `7200`.
- **Audio WebSocket Port**: The Launcher streams audio to the Agent Service on port `8080`.

---

## Long-term Vision

- VR overlay via OpenXR layer
- Additional aircraft support (F/A-18C, F-16C)
- Multi-player/wingman coordination
- AI personality customization

