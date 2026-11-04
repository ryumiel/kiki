# Jester RIO Knowledge

## Overview

Jester is the AI RIO (Radar Intercept Officer) in DCS World's F-14 Tomcat
module. Kiki controls Jester by sending DCS device commands through the VAICOM
adapter, the same channel used for comm-menu automation. Two device IDs are
involved: Device 62 (JESTERAI) handles direct commands (radar modes, silence)
and wheel menu navigation; Device 1 (PROXY) handles LANTIRN tracking, auto-designation, pause/resume, and SET commands for radio and
TACAN channel tuning. Commands sent to the wrong device are silently ignored by
DCS with no error feedback.

This note complements the canonical routing decision in [../adr/intent-routing-radio-gating.md](../adr/intent-routing-radio-gating.md) and the VAICOM adapter entry doc in [../../crates/kiki-dcs/src/vaicom/README.md](../../crates/kiki-dcs/src/vaicom/README.md). It keeps the device-level execution details, menu-sequence behavior, and matching heuristics that are too implementation-specific for the decision record itself.

## Key Learnings

### 1. The Two Device IDs and What Each Handles

Device 62 (`JESTERAI`) takes the direct radar and silence commands and the wheel-menu navigation
sequences; device 1 (`PROXY`) takes the LANTIRN, pause/resume and tuning controls. The device table and
command ranges live in
[../../crates/kiki-dcs/src/vaicom/jester/architecture.md](../../crates/kiki-dcs/src/vaicom/jester/architecture.md)
(Device ID Assignments, PROXY Command Range). Direct commands carry their `device_id` in the
[command catalog](../../contracts/aircraft/f-14/commands.json). Menu entries have a null
`device_id`: the catalog supplies menu paths, while the
[sequence implementation](../../crates/kiki-dcs/src/vaicom/jester/sequences.rs) supplies device 62.
[SET execution](../../crates/kiki-dcs/src/vaicom/jester/mod.rs) supplies device 1.

Sending a command to the wrong device produces **no error** — DCS
silently drops the command. This was the root cause of broken radio tuning before the PROXY device
path was introduced.

### 2. Wheel Menu Sequences: Paths Are Nested Option Numbers

The Jester wheel menu is navigated as a sequence of `(menu_open, option_select)` pairs using
device 62 and command 3550. Option numbers are 1-indexed offsets from the base command.

Example sequences (from `crates/kiki-dcs/src/vaicom/jester/sequences.rs`):
- `RADAR_TWS_AUTO`: `[1, 1]` — open wheel, select option 1 (Radar), then option 1 (TWS Auto)
- `RADAR_RWS`: `[1, 2]`
- `RADAR_PULSE_STT`: `[1, 3]`
- `RADAR_PD_STT`: `[1, 4]`
- `WEAPON_PHOENIX`: `[2, 1]`
- `WEAPON_SPARROW`: `[2, 2]`
- `WEAPON_SIDEWINDER`: `[2, 3]`
- `CM_CHAFF`: `[5, 1]`
- `CM_FLARE`: `[5, 2]`

Menu sequences are defined in `jester.json` as JSON arrays (e.g., `"sequence": [2, 1]`) and loaded
by `IntentCatalog` as `Vec<u8>`. The `JesterCommand::command_type()` method returns `CommandType::MenuSequence(&[u8])`
for each command variant.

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

CLI flags and examples live in [kiki-tools](../../crates/kiki-tools/README.md#jester-channel-tuning).
The [shared encoder](../../crates/kiki-dcs/src/vaicom/jester/tuning.rs) validates
and encodes both CLI and normal runtime actions. Core still resolves runtime
mappings from the aircraft catalog; Rio passes semantic channel/band/mode fields.
The CLI sends directly to VAICOM and does not establish in-mission acceptance.

### 5. State Awareness: Reading Radar Mode from Chunk 10

VAICOM state Chunk 10 (`TomcatState` / `Chunk10Payload`) exposes RIO state flags that can be
used to determine the current radar mode and selected weapon. `JesterState::from_chunk10()` maps
these flags to `RadarMode` and `WeaponType` enum variants.

Redundancy filtering: `JesterState::is_redundant()` checks whether a command would result in
no state change (e.g., sending `RADAR_TWS_AUTO` when TWS Auto is already active) and suppresses
the command. This prevents unnecessary menu activations.

Files: `crates/kiki-dcs/src/vaicom/jester/state.rs`

Key enums:
- `RadarMode`: `TwsAuto`, `Rws`, `PulseStt`, `PdStt`, `BreakLock`
- `WeaponType`: `Phoenix` (am182 flag), `Sparrow`, `Sidewinder`

### 6. JesterController: Serialized Async Execution

`JesterController` wraps the execute path behind a `tokio::sync::Mutex` to serialize concurrent
Jester command requests. It is `Send + Sync` for safe use across async task boundaries.
Construction requires `Arc<VaicomClient>` and `&IntentCatalog` — the controller builds an
`IntentMatcher` from the catalog at initialization for voice-to-command matching.

The `InternalTestUnverified` command variant exists solely to maintain test coverage for error
paths (the "unverified command" code path) now that all production commands are verified. Do
not use it in production code.

Files: `crates/kiki-dcs/src/vaicom/jester/mod.rs`

### 7. Intent Routing Through the Tool Bridge

Jester intents flow from Rio's voice pipeline through the Core's `ToolBridge`:

1. A conversation provider proposes an `execute_jester` function call.
2. Rio's conversation-tool validation checks the intent and arguments against
   the advertised schema through `validateProposal()`.
3. `RioCoordinator.sendToolRequest()` sends a `tool_request` IPC message to
   Core on WebSocket port 7200.
4. `ToolBridge::execute()` (Rust) routes `JESTER.*` intents to `evaluate_jester()`
5. Core resolves verified execution data from `contracts/aircraft/f-14/commands.json`.
   Direct commands become existing `DeviceAction` queue messages; menu commands
   become `JesterCommand` messages using their sequence.
6. The serial VAICOM manager checks state freshness and sends direct actions as
   a single `DeviceControl.extsequence` item, or executes the legacy menu helper.

`JesterHandler` is a separate convenience API for aircraft-catalog lookup,
argument validation and coordinator dispatch; provider sessions use the
conversation-tool path above.

`evaluate_jester()` in `crates/kiki-runtime/src/tool_bridge.rs` applies ICS and
phase gating (with the existing CLI bypass). Unknown intent IDs return
`INTENT_UNKNOWN`; Core then rejects unverified or incomplete execution mappings
with `NOT_IMPLEMENTED`. Caller menu
overrides apply only to catalog menu commands; caller device fields and menu
sequences cannot replace a direct command's catalog mapping. Queue admission is
reported as `queued`, not confirmation of DCS execution. The separate
`JesterController` API remains available to typed callers.

Related decision: [../adr/intent-routing-radio-gating.md](../adr/intent-routing-radio-gating.md)

### 8. ATC Intent wMsg IDs

ATC comm intents map to VAICOM `wmsg_id` values sourced from `DcsMessageTable.cs` in
the VAICOM-Community repository. Key ranges:

- Airfield ATC: wmsg_id 4099–4114 (engine start, taxi, takeoff, inbound, approach variants)
- Carrier ATC: wmsg_id 4188–4204 (launch, inbound, marshall, ball call, waveoff, bolter)

The `RoutingCategory::Atc` maps to `"ATC"` reccat string for VAICOM recipient filtering.
All ATC intent IDs are cross-referenced in `crates/kiki-core/src/intents/catalog.rs` and
`crates/kiki-dcs/src/vaicom/intents.rs`.

### 9. Intent Matching: Catalog-Driven IntentMatcher

As of Phase 5, intent matching is handled by `IntentMatcher` (in `crates/kiki-dcs/src/vaicom/jester/intents.rs`),
built from `IntentCatalog` at startup via `IntentMatcher::from_catalog(&catalog)`. The matcher owns
`Vec<OwnedIntentPattern>` with `Vec<String>` phrases and keywords (no `&'static` references).

The matching algorithm uses three confidence tiers:
- **1.0 (exact phrase)**: Input exactly matches a phrase from `jester.json`
- **0.9 (contained phrase)**: A catalog phrase is found within the input
- **0.7 (keyword)**: A keyword from `jester.json` matches within the input

Keywords are hand-curated in `jester.json` (not auto-generated from phrase splitting) to avoid
false positives from common short words like "be", "up", "way", "data".

Adding a new intent requires:
1. A `jester.json` entry (id, phrases, keywords, command_type, execution data)
2. A `JesterCommand` enum variant in `commands.rs`
3. A `from_intent_id()` match arm in `commands.rs`

## Common Pitfalls

- **Wrong device ID for SET commands**: SET commands (10000–10099) routed to device 62
  (JESTER) are silently dropped. They must go to device 1 (PROXY). This affected `tune-radio`
  and `tune-tacan` before `PROXY_DEVICE_ID` was introduced. A regression test
  (`test_set_command_uses_proxy_device`) guards this in `crates/kiki-dcs/src/vaicom/jester/sequences.rs`.

- **No frequency tuning via Jester SET commands**: `CMD_SET_TUNE_ARC182 = 10015` only accepts
  channel presets (1–30), not MHz frequencies. VAICOM's frequency knob counter commands
  (`RADIO_VHF_FREQ_*_RIO`) target device 4 (the physical ARC-182 cockpit device), not device 62.

- **Menu sequence state left open**: If a menu sequence fails partway (e.g., DCS paused mid-
  sequence), the Jester wheel may remain open. Subsequent commands may select wrong options.
  The `JesterState.menu_open` flag tracks this but relies on command history, not cockpit state.

- **Silence/Unsilence use direct command 3564**: The current catalog uses device 62
  with value -1.0 to silence and 0.0 to unsilence, without wheel navigation.
  The separate `JesterController` records these commands in `JesterState`; the
  runtime queue path does not use that controller's local state.

- **Jester integration tests: array literal type mismatch**: `&[u8; 3]` and `&[u8; 2]` are
  different types and cannot be mixed in a single array literal. Coerce to `&[u8]` first.
  Example: `let seq: &[u8] = &[1, 2, 3];` before building a tuple array.

- **Intent naming collision in TypeScript**: `JesterIntent` exists both as an interface in
  `rio/src/coordinator/jester.ts` and as a type in `rio/src/contracts/index.ts`. Use import aliases
  when both are needed in the same file.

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
