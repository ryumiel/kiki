# VAICOM Adapter

## Purpose

The `vaicom` module owns Kiki's adapter for patched VAICOM Lua running inside
DCS World. It sends VAICOM UDP commands, listens for state and event streams,
normalizes recipient and radio data for the runtime, and exposes the Jester-
specific execution layer used by the CLI and the runtime tool bridge.

## Public API / Entry Points

Representative entry points are listed below; [the module exports](mod.rs) own the full set.

- `VaicomClient` for sending `mission.player.requestupdate`,
  `mission.player.aicomms`, and `mission.player.devicecontrol` traffic.
- `VaicomStateListener` and `VaicomEventListener` for standalone UDP consumers.
  Core receives panel state and radio events through the [producer bridge](../producer.rs).
- `execute_comm_intent` and `send_intent_direct` for comm-intent execution.
- `RecipientRegistry` and `VaicomRadioState` for runtime-facing normalized
  recipient and radio views.
- `execute_jester` (public alias), `execute_jester_command`, `IntentMatcher`, `JesterCommand`,
  and `JesterState` for the F-14 Jester execution path.

## Quick Reference

| Need | Current home |
|------|--------------|
| UDP ports 33491, 33492, 44111 | [../../../../docs/ipc/vaicom-dcs-udp.md](../../../../docs/ipc/vaicom-dcs-udp.md) |
| Comms-state architecture and freshness rules | [../../../../docs/arch/vaicom-comms-model.md](../../../../docs/arch/vaicom-comms-model.md) |
| Cross-source data-plane merge | [../../../../docs/arch/unified-dcs-data-plane.md](../../../../docs/arch/unified-dcs-data-plane.md) |
| Patch DCS with VAICOM Lua | [../../../../docs/tools/dcs-patcher-cli.md](../../../../docs/tools/dcs-patcher-cli.md) |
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
| [dcs-patcher CLI](../../../../docs/tools/dcs-patcher-cli.md) | Apply, inspect, and revert persistent DCS Lua patches |
| [VAICOM Live Test](../../../../docs/tools/vaicom-live-test.md) | Validate the live VAICOM stack against a running DCS mission |

## Supporting Docs

| Document | Role |
|----------|------|
| [VAICOM & DCS Integration Knowledge](../../../../docs/knowledge/vaicom-and-dcs.md) | Practical integration pitfalls and field-proven notes |
| [Jester RIO Knowledge](../../../../docs/knowledge/jester-rio.md) | Jester execution details, menu behavior, and matching heuristics |
| [VAICOM Debugging Case Studies](../../../../docs/knowledge/vaicom-debugging-case-studies.md) | Debugging investigations and protocol failure patterns |

### Domain Conversion

- `vaicom_state_to_snapshot()` in `mod.rs` converts `VaicomState` into a
  `VaicomSnapshot` (kiki-core domain type). This consolidates mission/player
  extraction, radio normalization, recipient reconciliation (including callsign
  and carrier normalization previously in `kiki-api`), and terrain preset
  loading into a single conversion boundary.
- `RecipientRegistry::to_domain_map()` converts protocol `Recipient` entries
  into `CommsRecipient` (kiki-core) with normalized callsigns and frequencies.
- `RecipientRegistry::find_exact()` accepts both raw callsigns and the same
  normalized callsigns used by domain conversion. Raw exact matches take
  precedence; lookup returns the original recipient so execution retains its
  unit ID, radio frequency, and VAICOM category.

## Quickstart

From the workspace root, run `cargo test -p kiki-dcs --test vaicom_integration`
to exercise the loopback fixtures without a running simulator. See the
[operational runbooks](#operational-runbooks) for live checks.

## Automated Test Fixtures

[VaicomClient](client.rs) retains production defaults in `new()` and accepts
an explicit socket address through `with_target()`. Test callers bind and retain
a loopback listener on port `0`, then pass its actual address; invalid destination
port `0` fails without production fallback. The explicit constructor binds its
source socket to loopback in the destination's address family.

[CommandReceiver](mock/command_receiver.rs) supports `start_on_port(0)` and
joined `shutdown()`. [VaicomMockServer](mock/mod.rs) binds before returning from
`start()` and owns all sender tasks; `shutdown()` cancels and joins them,
including tasks previously cancelled by synchronous `stop()`. Drop cancels
workers as a failure fallback. Callers keep state/event destination listeners
alive until worker shutdown; mock configuration uses explicit state destinations.

[Integration tests](../../tests/vaicom_integration.rs) check command/event/state
separation across concurrent fixtures, occupied-fixture bind failures, and
repeated joined shutdown. The [runtime bench](../../../kiki-runtime/tests/README.md#parked-f-14b-taxi-command-bench)
adds the real queue and executor path and links controlled production-port
occupancy qualification. Automated tests require no installed simulator endpoints.

## Key Constraints

- For live operation, the VAICOM Pro application must not run at the same time as Kiki.
- DCS must have the VAICOM Lua scripts installed, either through the patcher
  workflow or an equivalent installation path.
- Jester radio tuning remains channel-based through PROXY commands. See
  [jester/architecture.md](jester/architecture.md) for the device split and
  command routing details.
