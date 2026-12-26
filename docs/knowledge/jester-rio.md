# Jester RIO Knowledge

## Overview

Jester is the AI RIO (Radar Intercept Officer) in DCS World's F-14 Tomcat
module. Kiki controls Jester by sending DCS device commands through the VAICOM
adapter, the same channel used for comm-menu automation. Two device IDs are
involved: Device 62 (JESTERAI) handles direct commands (radar modes, silence)
and wheel menu navigation; Device 1 (PROXY) handles LANTIRN tracking, auto-designation, pause/resume, and SET commands for radio and
TACAN channel tuning. Commands sent to the wrong device are silently ignored by
DCS with no error feedback.

See the [routing decision](../adr/intent-routing-radio-gating.md) for radio
gating and the [VAICOM adapter](../../crates/kiki-dcs/src/vaicom/README.md)
for execution entry points.

## Key Learnings

### 1. The Two Device IDs and What Each Handles

Device 62 (`JESTERAI`) takes the direct radar and silence commands and the wheel-menu navigation
sequences; device 1 (`PROXY`) takes the LANTIRN, pause/resume and tuning controls. The device table and
command ranges live in
[../../crates/kiki-dcs/src/vaicom/jester/architecture.md](../../crates/kiki-dcs/src/vaicom/jester/architecture.md)
(Device ID Assignments, PROXY Command Range). Direct commands carry their `device_id` in the
[command catalog](../../contracts/aircraft/f-14/commands.json). Menu entries have a null
`device_id`: the catalog supplies menu paths, while the
[wheel executor](../../crates/kiki-dcs/src/vaicom/jester/mod.rs) supplies device 62.

Sending a command to the wrong device produces **no error** — DCS
silently drops the command. This was the root cause of broken radio tuning before the PROXY device
path was introduced.

### 2. Wheel Menu Sequences: Paths Are Nested Option Numbers

Each number selects an option in the current menu. For example, the
`JESTER.WEAPON_PHOENIX` path `[2, 1]` selects option 2 after opening the
wheel and then option 1 in the submenu. See the
[adapter routing notes](../../crates/kiki-dcs/src/vaicom/jester/architecture.md#command-routing)
for the corresponding device commands.

### 3. Direct Commands Bypass the Wheel Menu

Some Jester commands use a single device action rather than a menu sequence:
- `SILENCE` / `UNSILENCE`: Direct command 3564 to device 62 (value -1.0 / 0.0)
- `RADAR_BREAK_LOCK`: Direct command 3577 to device 62

These are preferable when available because they are more reliable than multi-step menu
navigation (no timing dependency, no intermediate menu state to manage).

### 4. Radio Channel Tuning via SET Commands (ARC-182 and TACAN)

There is **no frequency-based SET command** for the ARC-182 radio. VAICOM's own frequency
tuning uses a 354-line `RIO_SetDeviceSequenceManualRadio.cs` Jester menu digit-by-digit
navigation — fragile and out of scope. Kiki supports channel-based tuning only.

SET command constants (sent to `PROXY_DEVICE_ID = 1`):
- `CMD_SET_TUNE_ARC182 = 10015` — ARC-182 channel (1–30), encoded as `0.{channel:02}`
  (e.g., channel 15 → `0.15`)
- `CMD_SET_TUNE_TACAN = 10016` — channel 1–126, encoded numerically as
  `sign * (channel * 10 + band_digit) / 10000`. Use positive for T/R and
  negative for A/A; `band_digit` is 0 for X and 1 for Y.

The installed **JESTER set commands** manual
(`UI/Manual/dcs/jester_set_commands_ab.html`, DCS 2.9.30.28738) gives
63X T/R as `0.0630` and 8Y A/A as `-0.0081`. A sign is numeric; letter
prefixes such as `t` or `a` are not floating-point values. The TACAN system
chapter states 126 channels in each band; the ARC-182 chapter states 30 presets.

CLI flags and examples live in [the Jester tuning CLI runbook](../tools/kiki-cli-jester-tuning.md).
The [shared encoder](../../crates/kiki-dcs/src/vaicom/jester/tuning.rs) validates
and encodes both CLI and normal runtime actions. Core still resolves runtime
mappings from the aircraft catalog; Rio passes semantic channel/band/mode fields.
The CLI sends directly to VAICOM and does not establish in-mission acceptance.

### 5. State Awareness: Reading Radar Mode from Chunk 10

VAICOM state Chunk 10 (`TomcatState` / `Chunk10Payload`) exposes RIO state flags that can be
used to determine the current radar mode and selected weapon. `JesterState::from_chunk10()` maps
these flags to `RadarMode` and `WeaponType` enum variants.

The [snapshot decoder](../../crates/kiki-dcs/src/vaicom/jester/state.rs)
reports `Unknown` when the flags cannot identify the mode or weapon.

### 6. Intent Routing Through the Tool Bridge

The [Rio boundary](../arch/rio-boundary.md) describes who owns simulator
access. The [DCS Core relay](../ipc/rio-voice-v4.md#dcs-core-relay) describes
how Integration publishes available tools and how Rio routes calls for the
selected activity. The [Core IPC guide](../ipc/core-rio.md) covers direct
clients.

`evaluate_jester()` in `crates/kiki-runtime/src/tool_bridge.rs` applies ICS and
phase gating (with the existing CLI bypass). Unknown intent IDs return
`INTENT_UNKNOWN`; Core then rejects unverified or incomplete execution mappings
with `NOT_IMPLEMENTED`. Caller menu
overrides apply only to catalog menu commands; caller device fields and menu
sequences cannot replace a direct command's catalog mapping. Queue admission is
reported as `queued`. DCS execution remains unconfirmed.

Related decision: [../adr/intent-routing-radio-gating.md](../adr/intent-routing-radio-gating.md)

### 7. ATC Intent wMsg IDs

ATC comm intents map to VAICOM `wmsg_id` values sourced from `DcsMessageTable.cs` in
the VAICOM-Community repository. Key ranges:

- Airfield ATC: wmsg_id 4099–4114 (engine start, taxi, takeoff, inbound, approach variants)
- Carrier ATC: wmsg_id 4188–4204 (launch, inbound, marshall, ball call, waveoff, bolter)

The `RoutingCategory::Atc` maps to `"ATC"` reccat string for VAICOM recipient filtering.
All ATC intent IDs are cross-referenced in `crates/kiki-core/src/intents/catalog.rs` and
`crates/kiki-dcs/src/vaicom/intents.rs`.

## Common Pitfalls

- **Wrong device ID for SET commands**: SET commands (10000–10099) routed to device 62
  (JESTER) are silently dropped. They must go to device 1 (PROXY).

- **No frequency tuning via Jester SET commands**: `CMD_SET_TUNE_ARC182 = 10015` only accepts
  channel presets (1–30), not MHz frequencies. VAICOM's frequency knob counter commands
  (`RADIO_VHF_FREQ_*_RIO`) target device 4 (the physical ARC-182 cockpit device), not device 62.

- **Menu sequence state left open**: If a menu sequence fails partway (e.g., DCS paused mid-
  sequence), the Jester wheel may remain open. Subsequent commands may select wrong options.
  Check the wheel in the cockpit before retrying.

- **Silence/Unsilence use direct command 3564**: The current catalog uses device 62
  with value -1.0 to silence and 0.0 to unsilence, without wheel navigation.

## Related Docs

- [VAICOM Adapter](../../crates/kiki-dcs/src/vaicom/README.md)
- [F-14 PROXY Device Architecture](../../crates/kiki-dcs/src/vaicom/jester/architecture.md)
- [ADR-007: Intent Routing and Radio Gating](../adr/intent-routing-radio-gating.md)
- [VAICOM & DCS Integration Knowledge](vaicom-and-dcs.md)


## LANTIRN and pause/resume PROXY controls

The installed F-14 **JESTER set commands** manual
(`UI/Manual/dcs/jester_set_commands_ab.html`, DCS 2.9.30.28738) specifies:
10009 inhibits auto-designation at 1 and enables it at 0; 10011 pauses Jester
at 1 and resumes at 0. This differs from muting speech.

Commands 10012 and 10013 select mission units named `LantirnTarget01` through
`LantirnTarget100` or zones named `LantirnZone01` through `LantirnZone100`.
The value is the integer suffix divided by 100. The modes are mutually
exclusive, and zero on either releases tracking. These names must be authored
in the mission; a numeric DCS object ID is not a substitute. `Cockpit/proxy_device.lua`
forwards the values to Jester's handlers on device 1.

Kiki's [behavior spec](../specs/comms-intents/flight-ground-jester-jtac.md#jester-proxy-behavior)
and [aircraft catalog](../../contracts/aircraft/f-14/commands.json) own the
supported request behavior and mappings. The larger installed PROXY API does
not imply that every external command is exposed by Kiki.
