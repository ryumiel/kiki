# F-14 PROXY Device Architecture

This module-local note describes the architecture of the F-14 PROXY device in
DCS World and how Kiki's VAICOM Jester adapter uses it to automate RIO tasks
that bypass the standard Jester menu.

## Overview

The Heatblur F-14 Tomcat module uses a multi-device architecture for its AI RIO (Jester). While most interactions occur through the radial menu (Device 62), many advanced or direct-set features are routed through a "PROXY" device (Device 1). This device acts as a bridge between external command inputs and the internal state of the RIO cockpit.

## Device ID Assignments

| Device ID | Name | Role |
|-----------|------|------|
| 1 | `PROXY` | Routes direct "SET" commands (10000+) to internal RIO handlers. |
| 62 | `JESTERAI` | Handles radial menu navigation and direct radar/crew interactions, including scan commands 3855 and 3856. |

## Command Routing

Apply the [Jester control priority](../../../../../docs/specs/comms-intents/flight-ground-jester-jtac.md#jester-control-priority)
when choosing catalog mappings. The current dispatcher follows the configured
mapping for each intent and has no automatic retry across control paths.

For absolute azimuth the serial worker uses JESTERAI 3855 (degrees / 65).
The optional `f14_azimuth` Export sample pairs cockpit arguments 82 and 80
with the classified Indicator 28 wheel in the same pilot capture. Only the
verified English contextual and scan azimuth layouts permit menu selection.
Each step requires a fresh sample from the same registration, unchanged
WCS mode and a bound client. A missing update stops the operation; the
worker logs confirmed intermediate presets and subsequent interruptions.
Indicator 28 also shows Jester subtitles. A nonempty unrecognized display
can therefore block admission during a callout. After selecting a preset,
allow up to six seconds for the reply to clear and the knobs to settle.
Send no correction until a closed wheel and both target settings are observed.

For normal Rio requests, Core resolves verified direct mappings from
`contracts/aircraft/f-14/commands.json` and admits existing `DeviceAction` queue
messages. The serial VAICOM manager sends each as one `DeviceControl.extsequence`
action after the same state-freshness check used for menu commands. Direct
requests do not open the wheel; caller sequence/device/value overrides do not
replace the catalog mapping. Menu commands retain their sequence path. Queue
admission reports `queued` and does not establish a DCS in-mission effect.

The original five direct catalog mappings are device 62: TWS (3589), RWS (3590), break
lock (3577), and silence/unsilence (3564 with values -1.0/0.0). The PROXY table
below also includes external controls beyond Kiki's runtime catalog. Silence
continues to use device 62. The F-14 pilot keyboard bindings in DCS
2.9.31.29434 also map VSL High/Low (3574–3575), radar range (3578–3583)
and ground/aircraft stabilization (3587–3588) to single device 62 presses.
Recheck these counter-assigned IDs against `Cockpit/command_defs.lua` and
`Input/F-14-Pilot/keyboard/default.lua` when the simulator changes.

The runtime catalog additionally maps auto-designation, pause/resume,
LANTIRN tracking, fixed azimuth presets and channel tuning to device 1. Fixed actions carry catalog
values; parameterized `set` entries carry `value_parameter` metadata. The
[parameter encoder](tuning.rs) validates the catalog-selected encoding: mission
indexes 1..100, radio presets 1..30, TACAN channels 1..126 with band and mode,
or absolute radar elevation and azimuth in whole degrees.
Core retains mapping and raw-value authority; Rio preserves semantic inputs.
For LANTIRN tracking, zero is reserved for the separate stop action. No mission-object
existence claim follows from dispatch.

For wheel commands the [serial VAICOM manager](../../../../kiki-runtime/src/runtime/vaicom_task.rs)
passes the sequence from `DcsCommand::JesterCommand` to
[`execute_jester_command`](mod.rs). One `DeviceControl.extsequence` opens
device 62's wheel with command 3550, then sends 3550 plus each option number
in order. Every action uses value 1.0. The adapter appends no close command.

Standalone tuning CLI commands
reuse the catalog and numeric encoder but send directly to VAICOM, without
Core's runtime eligibility gates. Both paths distinguish transport/admission
from an observed simulator effect.

See the [Jester behavior spec](../../../../../docs/specs/comms-intents/flight-ground-jester-jtac.md#jester-proxy-behavior)
for mission naming, mutual exclusion and acceptance criteria.

When Kiki sends a command to DCS via VAICOM, it is processed through the
following routing chain:

1. **Rio**: Proposes the intent and semantic command parameters.
2. **Core Runtime**: Queues a wheel sequence or a direct device action.
3. **VAICOM Lua**: Receives the action and calls `GetDevice(id):performClickableAction(command, value)`.
4. **DCS World**: Routes the call to the specific device script based on `id`.

### Routing Flow

```
┌──────────────┐      ┌──────────────┐      ┌────────────────────────┐
│ Rio/Agent    │─────►│ Core Runtime │─────►│ VAICOM Lua (DCS side)  │
└──────────────┘      └──────────────┘      └───────────┬────────────┘
                                                        │
                                          ┌─────────────┴─────────────┐
                                          │ performClickableAction()  │
                                          └─────────────┬─────────────┘
                                                        │
                         ┌──────────────────────────────┴──────────────────────────────┐
                         ▼                                                             ▼
             ┌──────────────────────┐                                      ┌──────────────────────┐
             │   Device 1 (PROXY)   │                                      │  Device 62 (JESTER)  │
             ├──────────────────────┤                                      ├──────────────────────┤
             │ CMD 10000 - 10099    │                                      │ CMD 3550 - 3725      │
             │ (Direct state sets)  │                                      │ (Menu navigation)    │
             └──────────────────────┘                                      └──────────────────────┘
```

### Scan angles

The F-14A/B set-command reference (Heatblur F-14 manual, DCS 2.9.31.29434,
page 1207) bounds azimuth 10033 and elevation 10034 to −1 through 1.
The proxy forwards that number unchanged. Neither source specifies a conversion
from clock direction or degrees to signed values. In F-14B RWS and TWS MAN, both
`RIO_RADAR_AZI_CENTER` and `RIO_RADAR_ELE_CENTER` read 26213, 32767 and 39321
for the respective absolute positions −0.2, 0 and +0.2. Repeating +0.2 on
elevation did not accumulate. In both modes, `list_indication(4)` showed
−16.0°, 0.0° and +12.0° for those elevation presets in the tactical symbols
immediately before `TID_RADEXT_UPPER`. The display reports scan center in
search and antenna elevation in STT (manual page 363). The graphical azimuth
limits had no numeric text.

In F-14B pilot-seat tests, JESTERAI 3855 alone set the center knob even
when the requested sector extended beyond ±65°. RWS (+50°, −40°, +26°)
retained ±40° and 8 bars; TWS MAN (+50°, −55°, +46°) retained ±20° and
4 bars. Three observations per request through at least 3.5 seconds showed
no width change. Sending zero restored the center in all six trials.
These knob readings cannot establish how the antenna handles the excess.
The installed `command_defs.lua` and RIO bindings assign scan width to
RADAR 3441/3443; PROXY 10033 forwards to 3855. No independent JESTERAI
width command was found. Keep the verified menu step for width changes.

### RIO seat: selected knobs and displayed pattern

In a human RIO F-14B mission, DCS-BIOS writes to `RIO_RADAR_AZI_SCAN`
and `RIO_RADAR_ELE_BARS` held through capture. Compare the TID dashed rays
against RWS references at the same viewpoint and check `TID_RADEXT_UPPER`
at unchanged elevation and range. Observed combinations (half-width / bars):

| Mode | Selector readings | Matching TID pattern | Upper readout |
| --- | --- | --- | --- |
| RWS | 10° / 1, 20° / 4, 40° / 2, 40° / 8 | As selected | 14, 36, 21, 64 respectively |
| TWS MAN | 10° or 20° with 2, 4 or 8 bars | 20° / 4 | 36 |
| TWS MAN | 40° with 2, 4 or 8 bars | 40° / 2 | 21 |

On entry from RWS 40° / 8, the selectors stayed at 40° / 8 while the
display matched 40° / 2. The two displayed TWS patterns agree with the
manual (page 402); the observed entry selection differs from its default.
These comparisons establish displayed coverage only. The readouts depend
on flight geometry and are not constants for decoding bar count. In
particular, a 10° selector does not confirm a 10° TWS sector or clearance
for a center beyond ±45°. Core enforces that limit at admission and
dispatch. The worker checks selector feedback and uses the effective width
for clearance. It cannot measure antenna movement.

Pilot-seat F-14B RWS checks of JESTERAI 3856 matched TID elevation at
+5°, −3°, +54°, −74° and 0°. Native 3882 changed the CLSN lamp from off to
on and a second explicit toggle restored off. Native 3841 moved the RWR
test switch from OFF to BIT and back. Forward lock followed by Break Lock
produced RWS → PD STT → RWS. The mode lamps cannot identify that target.
The current mission feed does not attest `AirTargetNN` identities or
`WaypointZoneNN` coordinates. Neither selected-track text nor a station
index authorizes a named lock or a waypoint overwrite.

For absolute scan elevation, Core divides negative degrees by 80 and
nonnegative degrees by 60. In 38 F-14B measurements, all 30 samples in
the accepted whole-degree range −74 through +54 matched the TID to its
0.1° resolution. At PROXY inputs −1 and +1, RWS (8 bars) displayed −74.2°
and +54.2°, while TWS MAN (4 bars) displayed −76.8° and +56.8°. These
observations vary both mode and bar count. Core rejects requests beyond the
shared whole-degree range. A queued request does not confirm a TID reading.

In TWS AUTO the WCS can take over the scan pattern when tracks are present
(manual page 402). During a live F-14B test, the elevation knob moved to
+0.2 while the TID stayed at +0.6°. The manager confirms RWS or TWS MAN
again before sending either command.

## PROXY Command Range

The PROXY device listens for commands in the `10000-10099` range. These are defined in the F-14 module's `command_defs.lua` and handled in `proxy_device.lua`.

| Command Constant | Value | Description |
|------------------|-------|-------------|
| `CMD_SET_LANTIRN_AUTO` | 10009 | Inhibit LANTIRN auto-designation (1=Inhibit, 0=Enable). |
| `CMD_SET_SILENCE` | 10010 | Force Jester silence (1=Silence, 0=Unsilence). |
| `CMD_SET_DISABLE` | 10011 | Pause/resume Jester AI (1=Pause, 0=Resume). |
| `CMD_SET_TRACK_UNIT` | 10012 | Track named mission unit LantirnTarget01–100 (index / 100); 0 releases tracking. |
| `CMD_SET_TRACK_ZONE` | 10013 | Track named mission zone LantirnZone01–100 (index / 100); 0 releases tracking. |
| `CMD_SET_TUNE_ARC182` | 10015 | Tune ARC-182 to a channel preset (0.01-0.30 maps to 01-30). |
| `CMD_SET_TUNE_TACAN` | 10016 | Tune channel 1–126: positive T/R, negative A/A; value magnitude `(channel*10 + Y-bit)/10000`. |
| `PROXY_Jester_radar_azimuth` | 10033 | RWS or TWS MAN azimuth knob preset. |
| `PROXY_Jester_radar_elevation` | 10034 | Forwarder to 3856; Core uses 3856 directly. |

## Jester Menu Commands

Commands in the `3550-3725` range are handled directly by the Jester AI device (Device 62). These primarily control the opening, closing, and selection of items in the radial menu.

| Command | Value | Purpose |
|---------|-------|---------|
| 3550 | 1 / -1 | Toggle or Open the Jester Menu. |
| 3551-3558 | 1.0 | Select Menu Option 1 through 8. |
| 3725 | 1.0 | Close the Jester Menu. |

## How PROXY Routing Works

The PROXY device uses the DCS Lua `listen_command` system. When a command in its registered range is received:

1. The `ProcCommand(command, value)` function is triggered in the module's `proxy_device.lua`.
2. This function dispatches the command to internal RIO logic (e.g., updating the radio device state or Jester's internal "quiet" flag).
3. This bypasses the need for Jester to "move his hands" in the cockpit, allowing for near-instantaneous updates.

## Implications for Kiki

When implementing new Jester or RIO features in Kiki, developers must choose
the correct Device ID based on the command range:

* **Use device 1 (`PROXY`)** for any command ≥ 10000. These are generally faster and more reliable as they don't depend on the state of the radial menu.
* **Use device 62 (`JESTERAI`)** for radial menu navigation (sequences) or direct radar commands (e.g., 3589 for TWS mode).

**Note**: Sending a PROXY command to the JESTER device (or vice versa) results in a silent failure where DCS ignores the command without logging an error.

## Related Docs

* [../README.md](../README.md)
* [docs/knowledge/jester-rio.md](../../../../../docs/knowledge/jester-rio.md)
* [docs/adr/intent-routing-radio-gating.md](../../../../../docs/adr/intent-routing-radio-gating.md)

## Source References

Technical details in this document are derived from analysis of the following DCS F-14 module files (found in the DCS installation directory):

* `Mods/aircraft/F14/Cockpit/devices.lua`: Defines device ID constants.
* `Mods/aircraft/F14/Cockpit/command_defs.lua`: Defines command ranges and names.
* `Mods/aircraft/F14/Cockpit/proxy_device.lua`: Implementation of the command bridge.
* `Scripts/Aircrafts/F-14/Cockpit/RIO/Atoms.cs`: (VAICOM Community Source) Reference for AIRIO command mappings.

* `Mods/aircraft/F14/UI/Manual/dcs/jester_set_commands_ab.html`: mission naming,
  value meanings and mutually exclusive LANTIRN tracking modes (DCS 2.9.30.28738).
