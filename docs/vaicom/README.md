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
| [F-14 PROXY Device](architecture/f14-proxy-device.md) | DCS F-14 PROXY device command routing architecture |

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

### Jester Radio Tuning

The system supports Jester-controlled radio tuning via SET commands routed through the DCS F-14 **PROXY device (device 1)**:
- **ARC-182**: CMD_SET_TUNE_ARC182 (10015) for channel presets (1-30).
- **TACAN**: CMD_SET_TUNE_TACAN (10016) for channels (1-126, X/Y band).

CLI usage examples:
- `cargo run --bin naval-aviation-core -- vaicom jester tune-radio 5`
- `cargo run --bin naval-aviation-core -- vaicom jester tune-tacan 63`

Note: Only channel-based tuning is supported. Frequency-based tuning via PROXY commands is not implemented in VAICOM's command atoms. See [F-14 PROXY Device Architecture](architecture/f14-proxy-device.md) for details on DCS command routing.

### ATC Communications

Full support for DCS airfield and carrier ATC flows:
- **30 Intents**: Comprehensive coverage of all standard ATC/Carrier requests.
- **Targeted Comms**: Use the `--recipient` flag to specify which tower or carrier to address.
- **Discovery**: List available recipients in the current mission via `cargo run --bin naval-aviation-core -- vaicom recipients`. Use `--raw` for a full debug dump of the recipient payload.

See [Comms Intent Specifications](../specs/comms-intents.md) for a full reference table of implemented ATC intents.

## Status

**Production-ready**: 302 unit tests passing, live testing verified against DCS World.

## Related Documentation

- [Comms Intent Specifications](../specs/comms-intents.md)
- [Architecture Overview](../arch/overview.md)
- [Getting Started](../getting-started.md)
