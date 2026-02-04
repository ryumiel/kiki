# System Architecture Overview

> **Status:** Living document reflecting current implementation state.
> **Last Updated:** February 2026 (Migration to `/docs/arch/`)

This document describes the high-level architecture of the Naval Aviation Voice Companion for DCS (VR), codename "Jarvis".

---

## System Overview

The system follows a **two-service architecture**:

1. **Rust Core** (`core/`) - Authoritative local service handling DCS telemetry, context management, rule evaluation, and tool execution.
2. **Agent Service** (`agent-service/`) - Node/TypeScript service handling voice agent, intent recognition, and AI orchestration.

```
┌─────────────────────────────────────────────────────────────────────────────┐
│                              Naval Aviation Companion                        │
├─────────────────────────────────────────────────────────────────────────────┤
│                                                                              │
│  ┌─────────────┐         WebSocket          ┌─────────────────────────────┐ │
│  │             │◄──────────────────────────►│                             │ │
│  │  Rust Core  │        JSON IPC            │     Agent Service           │ │
│  │  (Local)    │        Port: 7200          │     (AI/Voice)              │ │
│  │             │                            │                             │ │
│  └──────┬──────┘                            └──────────────┬──────────────┘ │
│         │                                                  │                │
│         │                                                  │                │
│         ▼                                                  ▼                │
│  ┌─────────────┐                            ┌─────────────────────────────┐ │
│  │  DCS World  │                            │  LiveKit + xAI Grok         │ │
│  │  (DCS-BIOS) │                            │  (Realtime Voice)           │ │
│  └─────────────┘                            └─────────────────────────────┘ │
│                                                                              │
└─────────────────────────────────────────────────────────────────────────────┘
```

---

## Two-Lane Behavior Model

The system uses a **two-lane architecture** to balance reliability with AI capabilities:

| Lane | Purpose | Characteristics |
|------|---------|-----------------|
| **Local Lane** | Safety/latency-critical | Deterministic, works offline, hard-realtime |
| **AI Lane** | Natural dialogue, coaching | Cloud-dependent, best-effort latency |

**Local Lane** handles:
- Checklist triggers and execution
- On-speed AOA coaching callouts
- Rate-limited warnings
- Blocked reason generation

**AI Lane** handles:
- Voice transcription (STT)
- Intent recognition and slot extraction
- Comm phrasing and grading
- Tool call decisions

---

## Data Flow

```
DCS World                                     Naval Aviation Core
    │                                                │
    ▼                                                ▼
┌─────────────┐                              ┌─────────────────┐
│  DCS-BIOS   │──UDP multicast──────────────►│   UdpListener   │
│ Export.lua  │  239.255.50.10:5010          └────────┬────────┘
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
- **Authoritative Contracts**: All message fields are defined in [shared/contracts/](../../shared/contracts/). **Do not restate schema fields here.**
- **VAICOM Integration**: Detailed protocol and integration notes are in [docs/vaicom/README.md](../vaicom/README.md).
- **Core WebSocket Port**: The canonical port for Core is `7200`.

---

## Long-term Vision

- VR overlay via OpenXR layer
- Additional aircraft support (F/A-18C, F-16C)
- Multi-player/wingman coordination
- AI personality customization
