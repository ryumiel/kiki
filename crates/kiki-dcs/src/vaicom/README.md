# VAICOM Adapter

## Purpose

The `vaicom` module owns Kiki's adapter for patched VAICOM Lua running inside
DCS World. It sends VAICOM UDP commands, listens for state and event streams,
normalizes recipient and radio data for the runtime, and exposes the Jester-
specific execution layer used by the CLI and the runtime tool bridge.

## Public API / Entry Points

- `VaicomClient` for sending `mission.player.requestupdate`,
  `mission.player.aicomms`, and `mission.player.devicecontrol` traffic.
- `VaicomStateListener` and `VaicomEventListener` for ingesting UDP state and
  radio-event streams.
- `execute_comm_intent` and `send_intent_direct` for comm-intent execution.
- `RecipientRegistry` and `VaicomRadioState` for runtime-facing normalized
  recipient and radio views.
- `execute_jester_command`, `execute_jester`, `IntentMatcher`, `JesterCommand`,
  and `JesterState` for the F-14 Jester execution path.

## Quick Reference

| Need | Current home |
|------|--------------|
| UDP ports 33491, 33492, 44111 | [../../../../docs/ipc/vaicom-dcs-udp.md](../../../../docs/ipc/vaicom-dcs-udp.md) |
| Comms-state architecture and freshness rules | [../../../../docs/arch/vaicom-comms-model.md](../../../../docs/arch/vaicom-comms-model.md) |
| Cross-source data-plane merge | [../../../../docs/arch/unified-dcs-data-plane.md](../../../../docs/arch/unified-dcs-data-plane.md) |
| Patch DCS with VAICOM Lua | [../../../../docs/tools/vaicom-patcher-cli.md](../../../../docs/tools/vaicom-patcher-cli.md) |
| Validate against a live mission | [../../../../docs/tools/vaicom-live-test.md](../../../../docs/tools/vaicom-live-test.md) |
| F-14 PROXY vs JESTER device IDs (1 vs 62) | [jester/architecture.md](jester/architecture.md) |

## Canonical Docs

| Document | Role |
|----------|------|
| [VAICOM <-> DCS UDP](../../../../docs/ipc/vaicom-dcs-udp.md) | Wire-level transport, ports, message sequencing, and examples |
| [VAICOM Comms Model](../../../../docs/arch/vaicom-comms-model.md) | Stable comms-state architecture, recipient normalization, and event semantics |
| [Unified DCS Data Plane](../../../../docs/arch/unified-dcs-data-plane.md) | Cross-source merge and publication boundary for VAICOM, DCS-BIOS, and DCS Lua |
| [Comms Intents](../../../../docs/specs/comms-intents.md) | Implemented comm-intent behavior and user-facing semantics |

## Local Supporting Docs

| Document | Role |
|----------|------|
| [jester/architecture.md](jester/architecture.md) | F-14 PROXY versus Jester device routing and command-range ownership |
| [../../../kiki-tools/src/patcher/architecture.md](../../../kiki-tools/src/patcher/architecture.md) | Persistent VAICOM patching internals and DCS script mutation model |

## Operational Runbooks

| Document | Role |
|----------|------|
| [vaicom-patcher CLI](../../../../docs/tools/vaicom-patcher-cli.md) | Apply, inspect, and revert persistent VAICOM Lua patches |
| [VAICOM Live Test](../../../../docs/tools/vaicom-live-test.md) | Validate the live VAICOM stack against a running DCS mission |

## Supporting and Historical Docs

| Document | Role |
|----------|------|
| [VAICOM & DCS Integration Knowledge](../../../../docs/knowledge/vaicom-and-dcs.md) | Practical integration pitfalls and field-proven notes |
| [Jester RIO Knowledge](../../../../docs/knowledge/jester-rio.md) | Jester execution details, menu behavior, and matching heuristics |
| [VAICOM Debugging Case Studies](../../../../docs/knowledge/vaicom-debugging-case-studies.md) | Debugging investigations and protocol failure patterns |
| [Archived Jester deep-integration history](../../../../docs/archive/jester-deep-integration.md) | Historical design and rollout record preserved after the module-local Jester docs became canonical |
| [VAICOM Integration Report](../../../../docs/archive/vaicom-integration-report.md) | Historical implementation report kept for reference |

## Key Constraints

- The VAICOM Pro application must not run at the same time as Kiki.
- DCS must have the VAICOM Lua scripts installed, either through the patcher
  workflow or an equivalent installation path.
- Jester radio tuning remains channel-based through PROXY commands. See
  [jester/architecture.md](jester/architecture.md) for the device split and
  command routing details.
