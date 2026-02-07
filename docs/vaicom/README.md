# VAICOM PRO Integration

Documentation for VAICOM PRO integration with naval-aviation-core.

## Overview

**VAICOM PRO** is the primary integration method for DCS communication automation. naval-aviation-core **replaces** the VAICOM Pro Application, communicating directly with DCS via VAICOM's Lua scripts.

```
┌─────────────────────┐     UDP (33491/33492/44111)     ┌─────────────────┐
│  naval-aviation-core │◄──────────────────────────────►│    DCS World    │
│   (replaces VAICOM   │                                │  (VAICOM Lua    │
│    Pro Application)  │                                │   scripts)      │
└─────────────────────┘                                 └─────────────────┘
```

## Quick Reference

| Component | Version | Location |
|-----------|---------|----------|
| VAICOM PRO Scripts | 3.0.8.1+ | Patched into DCS |
| Core Integration | `src/adapters/vaicom/` | Rust implementation |
| Patcher Tool | `jarvis-utils/src/bin/vaicom_patcher.rs` | CLI binary |

## Documentation Index

### Reports

| Document | Description |
|----------|-------------|
| [Integration Report](INTEGRATION-REPORT.md) | Comprehensive technical report covering implementation, protocol, and lessons learned |

### Architecture

| Document | Description |
|----------|-------------|
| [Protocol & Ports](architecture/protocol-and-ports.md) | UDP port architecture, message types, communication flow |
| [Dynamic Patching](architecture/dynamic-patching.md) | How VAICOM patches DCS scripts at runtime |

### Tools

| Document | Description |
|----------|-------------|
| [vaicom-patcher CLI](tools/vaicom-patcher-cli.md) | Persistent patching without VAICOM Pro App |

### Testing

| Document | Description |
|----------|-------------|
| [Live Test Guide](testing/live-test-guide.md) | Step-by-step validation of VAICOM communication stack |

### Troubleshooting

| Document | Description |
|----------|-------------|
| [Debugging Case Studies](troubleshooting/debugging-case-studies.md) | Real-world protocol debugging lessons |

## Key Concepts

### Why VAICOM Over Custom TCP

Original plan was a custom TCP Lua hook on port 44100. Switched to VAICOM PRO because:
- Better DCS version compatibility
- Maintained by active community
- Includes Jester AIRIO integration
- Handles DCS Lua environment restrictions

### Architecture Model

naval-aviation-core **replaces** the VAICOM Pro Application:
- VAICOM Pro App must NOT run simultaneously (port conflict)
- DCS must have VAICOM Lua scripts installed (via patcher or VAICOM Pro installer)
- naval-aviation-core binds to ports 33491, 33492, 44111

## Status

**Production-ready**: 95 unit tests passing, live testing verified against DCS World.

## Related Documentation

- [Comms Intent Specifications](../specs/comms-intents.md)
- [Architecture Overview](../arch/overview.md)
- [Getting Started](../getting-started.md)
