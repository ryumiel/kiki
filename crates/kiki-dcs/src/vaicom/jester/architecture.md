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
| 62 | `JESTERAI` | Handles radial menu navigation and direct radar/crew interactions (3550-3725). |

## Command Routing

For normal Rio requests, Core resolves verified direct mappings from
`contracts/aircraft/f-14/commands.json` and admits existing `DeviceAction` queue
messages. The serial VAICOM manager sends each as one `DeviceControl.extsequence`
action after the same state-freshness check used for menu commands. Direct
requests do not open the wheel; caller sequence/device/value overrides do not
replace the catalog mapping. Menu commands retain their sequence path. Queue
admission reports `queued` and does not establish a DCS in-mission effect.

The five direct catalog mappings are device 62: TWS (3589), RWS (3590), break
lock (3577), and silence/unsilence (3564 with values -1.0/0.0). The PROXY table
below is a separate command reference, not the mapping used for catalog silence.

When Kiki sends a command to DCS via VAICOM, it is processed through the
following routing chain:

1. **Rio or CLI**: Determines the intent and command parameters.
2. **Core Runtime**: Wraps the command in a `DeviceAction`.
3. **VAICOM Lua**: Receives the action and calls `GetDevice(id):performClickableAction(command, value)`.
4. **DCS World**: Routes the call to the specific device script based on `id`.

### Routing Flow

```
┌──────────────┐      ┌──────────────┐      ┌────────────────────────┐
│ Agent/CLI    │─────►│ Core Runtime │─────►│ VAICOM Lua (DCS side)  │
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

## PROXY Command Range

The PROXY device listens for commands in the `10000-10099` range. These are defined in the F-14 module's `command_defs.lua` and handled in `proxy_device.lua`.

| Command Constant | Value | Description |
|------------------|-------|-------------|
| `CMD_SET_LANTIRN_AUTO` | 10009 | Enable/Disable LANTIRN auto-track (1=Disable, 0=Enable). |
| `CMD_SET_SILENCE` | 10010 | Force Jester silence (1=Silence, 0=Unsilence). |
| `CMD_SET_DISABLE` | 10011 | Completely disable Jester AI (1=Disable, 0=Enable). |
| `CMD_SET_TRACK_UNIT` | 10012 | Track a specific unit ID (0.01-1.00 maps to 01-100). |
| `CMD_SET_TRACK_ZONE` | 10013 | Track a specific zone ID (0.01-1.00 maps to 01-100). |
| `CMD_SET_TUNE_ARC182` | 10015 | Tune ARC-182 to a channel preset (0.01-0.30 maps to 01-30). |
| `CMD_SET_TUNE_TACAN` | 10016 | Tune TACAN channel and band (Encoded numeric value). |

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

* `Scripts/Aircrafts/F-14/Cockpit/devices.lua`: Defines device ID constants.
* `Scripts/Aircrafts/F-14/Cockpit/command_defs.lua`: Defines command ranges and names.
* `Scripts/Aircrafts/F-14/Cockpit/proxy_device.lua`: Implementation of the command bridge.
* `Scripts/Aircrafts/F-14/Cockpit/RIO/Atoms.cs`: (VAICOM Community Source) Reference for AIRIO command mappings.
