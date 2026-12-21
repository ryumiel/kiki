# DCS Lua Script API Guide

## Scope

This is the Kiki-owned guide to the DCS Lua scripting surfaces that matter in this repo. It exists because the actual DCS installation scripts are the most reliable baseline for current behavior, while vendor API documents and public internet references can lag newer APIs, patched cockpit/UI surfaces, and concrete return-value shapes.

Ground truth for this document is the local material we actually work against:

- DCS World Open Beta 2.9.24.20232 actual script snapshot from a local DCS installation. On a developer machine, the baseline source is `<DCS install>/Scripts/`. When present, the versioned Kiki development copy at `.kiki-dev/dcs-backups/2.9.24.20232_openbeta/patched/Scripts/` is the corresponding snapshot we used during development. This repo does not ship those vendor files.
- [../../scripts/dcs/KikiExport.lua](../../scripts/dcs/KikiExport.lua)
- [../../scripts/dcs-sample/export.lua](../../scripts/dcs-sample/export.lua)
- [../../scripts/dcs-sample/VAICOMPRO/VAICOMPRO.export.lua](../../scripts/dcs-sample/VAICOMPRO/VAICOMPRO.export.lua)
- The VAICOM Lua patch sources embedded at compile time from `scripts/vaicom-lua/` (e.g., `Append.Core.RadioCommandDialogsPanel.lua`) are the cockpit/UI patch reference we compare against.

Secondary references used to reconcile naming, older documentation gaps, and runtime context:

- Local DCS install API docs under `<DCS install>/API/`. This repo does not ship copied DCS install API files.
- [ED FAQ: DCS World Scripting Engine](https://www.digitalcombatsimulator.com/en/support/faq/1249/)
- [ED FAQ: Lua environment](https://www.digitalcombatsimulator.com/en/support/faq/1253/)
- [Hoggit: Simulator Scripting Engine Documentation](https://wiki.hoggitworld.com/view/Simulator_Scripting_Engine_Documentation)
- [Hoggit: Scripting Engine Introduction](https://wiki.hoggitworld.com/view/Scripting_Engine_Introduction)
- [Forum: Which Lua does DCS use?](https://forum.dcs.world/topic/341264-which-lua-does-dcs-use/)
- [Forum: IDE setup for DCS Lua](https://forum.dcs.world/topic/283198-two-degrees-from-dcs-me-recommendations-for-setting-up-an-ide-for-lua/)

This guide is intentionally practical. It documents the runtime model, the script contexts, the hook/export APIs, and the additional cockpit/UI APIs that Kiki or VAICOM-derived integrations actually touch.

## Runtime Baseline

| Topic | What to assume |
|---|---|
| Source precedence | Treat the DCS World Open Beta 2.9.24.20232 local installation snapshot, mirrored in `.kiki-dev/dcs-backups/2.9.24.20232_openbeta/patched/Scripts/` when available, as the baseline for current behavior. Use ED docs, Hoggit, and forum posts as secondary context because they may lag the installed build. |
| Lua compatibility | Treat DCS scripting as Lua 5.1-compatible. The hook reference explicitly says standard Lua 5.1 libraries are present in that context, and community guidance for editor/runtime compatibility consistently points to Lua 5.1. Use Lua 5.1 for linting, syntax validation, and local experimentation. |
| Multiple Lua states | Do not assume mission scripts, Saved Games hooks, Saved Games export scripts, and cockpit/UI patch scripts share globals or memory. Official docs describe mission scripts as an isolated Mission Scripting Environment, while the DCS hook docs describe hook scripts as isolated environments loaded into the GUI Lua state. |
| Filesystem roots | `lfs.currentdir()` points at the DCS install root. `lfs.writedir()` points at the active Saved Games DCS directory. Kiki and VAICOM both use `lfs.writedir()` to locate user-space scripts. |
| Networking | The DCS export environment explicitly recommends LuaSocket and says LuaSocket 2.0 ships in the DCS script folders. Kiki and VAICOM both extend `package.path` and `package.cpath` to load it. |
| Multiplayer gating | Many `Lo*` export functions are hidden behind `LoIsObjectExportAllowed()`, `LoIsSensorExportAllowed()`, and `LoIsOwnshipExportAllowed()`. KikiExport is written to tolerate these gates by omitting restricted fields rather than failing the whole payload. |

## Script Surfaces

| Surface | How it is entered | Primary APIs | What we use it for |
|---|---|---|---|
| Mission scripting environment (SSE) | Mission initialization script, `DO SCRIPT`, `DO SCRIPT FILE`, AI task scripts, Lua predicates | `env`, `timer`, `world`, `coalition`, `trigger`, `missionCommands`, DCS classes like `Unit` and `Group` | General mission logic and world-state scripting. Kiki does not own this surface, but Hoggit/ED docs matter when reconciling DCS-side behavior. |
| Saved Games export script | `Saved Games\DCS...\Scripts\Export.lua` plus files `dofile()`'d from it | `LuaExport*` lifecycle callbacks, `Lo*` data accessors, `log`, `lfs`, optional LuaSocket | Kiki telemetry export, DCS-BIOS bootstrap, Tacview/SRS chaining, VAICOM export forwarding. |
| Saved Games hook scripts | `Saved Games\DCS...\Scripts\Hooks\*.lua` loaded by the simulator GUI state | `Sim.*`, `log.*`, `net.*`, `Export.Lo*`, `lfs`, hook callbacks | GUI/server automation, mission lifecycle hooks, multiplayer control. |
| Cockpit/UI patch scripts | Patched DCS install scripts such as `RadioCommandDialogsPanel.lua` | `base.*`, `GetDevice`, communicator APIs, message callbacks, cockpit device methods | VAICOM recipient discovery, radio tuning, message interception, AIRIO/Jester integration. |

## Mission Scripting Environment

Official DCS mission scripting documentation and Hoggit cover this surface better than the older DCS hook and export docs.

Important entrypoints and return rules:

- Mission initialization script/file runs before the first unit spawns and before the first trigger action.
- Trigger `DO SCRIPT` and `DO SCRIPT FILE` execute arbitrary Lua in the mission environment.
- Trigger `LUA PREDICATE` and AI `CONDITION (LUA EXPRESSION)` must return `true`, `false`, or `nil`.
- Group spawn conditions are also return-bearing: they must return a truthy value to allow spawn.

Frequently referenced mission singletons from the ED/Hoggit docs:

- `env`
- `timer`
- `land`
- `atmosphere`
- `world`
- `coalition`
- `trigger`
- `coord`
- `missionCommands`
- `voiceChat`
- `net`

Common mission-side patterns called out in Hoggit and community guidance:

- `timer.scheduleFunction(...)` for recurring updates.
- `world.addEventHandler(...)` for event-driven mission logic.
- `trigger.action.*` and `trigger.misc.*` for editor-trigger integration.

This guide does not attempt to duplicate the full SSE class and singleton catalog. Use the Hoggit SSE index for exhaustive mission-side coverage, and use the sections below for the hook/export/UI surfaces that Kiki actually touches.

## Saved Games Hooks: `lfs`, `DCS`/`Sim`, `log`, `net`, and callbacks

### Standard libraries and helpers

The DCS hook docs say hook scripts run with standard Lua 5.1 libraries plus DCS-specific globals. In the 2.9.24.20232 stock hook scripts, the control surface is accessed as `DCS.*`; older docs describe much of the same family as `Sim.*`. In practice, the hook context includes:

- base Lua 5.1 APIs such as `print`, `pairs`, `pcall`, and string/table helpers
- `math.*`
- `table.*`
- `string.*`
- `io.*`
- `os.*`
- `debug.*`
- `lfs`
- `DCS`
- `Sim` in older hook docs
- `log`
- `net`
- `Export`

### `lfs` in hooks

| Function | Returns | Notes |
|---|---|---|
| `lfs.currentdir()` | `string` | DCS install root. |
| `lfs.writedir()` | `string` | Active Saved Games DCS directory. |
| `lfs.tempdir()` | `string` | DCS temp directory, usually under `AppData\Local\Temp`. |
| `lfs.mkdir(path)` | `true` on success, otherwise `nil, error` | Standard LuaFileSystem semantics. |
| `lfs.rmdir(path)` | `true` on success, otherwise `nil, error` | Standard LuaFileSystem semantics. |
| `lfs.attributes(path[, name])` | attributes table or single attribute value; otherwise `nil, error` | Standard LuaFileSystem semantics. |
| `lfs.dir(path)` | iterator, directory object | Standard LuaFileSystem semantics. |
| `lfs.normpath(path)` | normalized path string | Listed in the DCS hook docs; DCS-specific convenience wrapper. |
| `lfs.realpath(path)` | resolved path string, otherwise `nil, error` | Listed in the DCS hook docs; DCS-specific convenience wrapper. |

### `DCS.*` in stock hooks, with older `Sim.*` names in legacy docs

The current stock hook scripts use `DCS.setUserCallbacks(...)`, `DCS.isServer()`, `DCS.getAvailableSlots(...)`, `DCS.stopMission()`, and `DCS.getLogHistory(...)`. The table below keeps the older hook-doc surface and maps it to the current `DCS.*` naming used by actual scripts in `patched/Scripts/Hooks/`.

| Function | Returns | Notes |
|---|---|---|
| `DCS.setPause(bool)` | no return documented | Pause/resume simulation. Server-side only. Older docs name this `Sim.setPause`. |
| `DCS.getPause()` | `bool` | `true` if simulation is paused. Older docs name this `Sim.getPause`. |
| `DCS.stopMission()` | no return documented | Stop current mission. Older docs name this `Sim.stopMission`. |
| `DCS.exitProcess()` | no return documented | Exit DCS process. Older docs name this `Sim.exitProcess`. |
| `DCS.isMultiplayer()` | `bool` | `true` in multiplayer mode. Older docs name this `Sim.isMultiplayer`. |
| `DCS.isServer()` | `bool` | `true` in server or single-player mode. Older docs name this `Sim.isServer`. |
| `DCS.getModelTime()` | `number` seconds | Simulation time. Older docs name this `Sim.getModelTime`. |
| `DCS.getRealTime()` | `number` seconds | Wall-clock time since application start. Older docs name this `Sim.getRealTime`. |
| `DCS.getMissionOptions()` | `table` | Returns `mission.options`. Older docs name this `Sim.getMissionOptions`. |
| `DCS.getMissionDescription()` | `string` | Localized `mission.descriptionText`. Older docs name this `Sim.getMissionDescription`. |
| `DCS.getAvailableCoalitions()` | `table` keyed by coalition id | Values contain at least `{ name = "..." }`. Older docs name this `Sim.getAvailableCoalitions`. |
| `DCS.getAvailableSlots(coalition)` | array of slot tables | Slot table shape: `{ unitId, type, role, callsign, groupName, country }`. Stock hook scripts pass side names such as `'red'`, `'blue'`, and `'neutrals'`. Older docs describe this as `Sim.getAvailableSlots(coalitionID)`. |
| `DCS.getCurrentMission()` | `table` | Currently loaded mission table. Use `DCS.getMissionOptions()` for reliable `mission.options`. Older docs name this `Sim.getCurrentMission`. |
| `DCS.getMissionName()` | `string` | Current mission name. Older docs name this `Sim.getMissionName`. |
| `DCS.getMissionFilename()` | `string` or `nil` | `nil` for multiplayer clients. Older docs name this `Sim.getMissionFilename`. |
| `DCS.getMissionResult(side)` | integer `0..100` | `side` is `'red'` or `'blue'`. Older docs name this `Sim.getMissionResult`. |
| `DCS.getUnitProperty(missionId, propertyId)` | property value, usually `string` | `propertyId` is one of the documented `Sim.UNIT_*` constants below. Older docs name this `Sim.getUnitProperty`. |
| `DCS.getUnitType(missionId)` | `typeId` | Shortcut for `DCS.getUnitProperty(missionId, Sim.UNIT_TYPE)`. Older docs name this `Sim.getUnitType`. |
| `DCS.getUnitTypeAttribute(typeId, attr)` | attribute value, usually `string` | Reads `Database.Objects[typeId][attr]`. Older docs name this `Sim.getUnitTypeAttribute`. |
| `DCS.writeDebriefing(str)` | no return documented | Writes custom text into the debriefing file. Older docs name this `Sim.writeDebriefing`. |
| `DCS.setUserCallbacks(cb_table)` | no return documented | Registers hook callbacks from the provided table. Older docs name this `Sim.setUserCallbacks`. |
| `DCS.makeScreenShot(name)` | no return documented | Creates a screenshot with the provided name. Older docs name this `Sim.makeScreenShot`. |
| `DCS.getLogHistory(from)` | `history, last_index` | `history` is an array of `{abstime, level, subsystem, message}`. Older docs name this `Sim.getLogHistory`. |
| `DCS.getConfigValue(path)` | config value | Reads a value from config state. Older docs name this `Sim.getConfigValue`. |

Additional `DCS.*` helpers observed in stock 2.9.24.20232 hook scripts:

| Function | Returns | Notes |
|---|---|---|
| `DCS.getSimulatorMode()` | simulator mode value | Used by stock `Hooks/webGUI.lua`. Not described in the older `Sim.*` reference we started from. |
| `DCS.isTrackPlaying()` | `bool` | Used by stock `Hooks/multislot.lua` to suppress hook actions while replaying tracks. |
| `DCS.exportToMiz(filename)` | result value | Used by stock `Hooks/webGUI.lua` to save mission state into a `.miz`. |

Documented `Sim.getUnitProperty()` ids:

```lua
Sim.UNIT_RUNTIME_ID
Sim.UNIT_MISSION_ID
Sim.UNIT_NAME
Sim.UNIT_TYPE
Sim.UNIT_CATEGORY
Sim.UNIT_GROUP_MISSION_ID
Sim.UNIT_GROUPNAME
Sim.UNIT_GROUPCATEGORY
Sim.UNIT_CALLSIGN
Sim.UNIT_HIDDEN
Sim.UNIT_COALITION
Sim.UNIT_COUNTRY_ID
Sim.UNIT_TASK
Sim.UNIT_PLAYER_NAME
Sim.UNIT_ROLE
Sim.UNIT_INVISIBLE_MAP_ICON
```

### `log.*`

| Function | Returns | Notes |
|---|---|---|
| `log.write(subsystem, level, message, ...)` | no return documented | If extra arguments are provided, DCS formats the message with `string.format(message, ...)`. |
| `log.set_output(file_without_ext, subsystem_rule, level_mask, output_mode)` | no return documented | Writes to `$WRITE_DIR/Logs/<file_without_ext>.log`. Use `log.set_output(name, '', 0, 0)` to close the output file. |

Documented log levels:

```lua
log.ALERT
log.ERROR
log.WARNING
log.INFO
log.DEBUG
log.ALL
log.TRACE
```

Documented output flags:

```lua
log.MESSAGE
log.TIME_UTC
log.TIME_LOCAL
log.TIME_RELATIVE
log.MODULE
log.LEVEL
log.FULL
```

### `net.*`

| Function | Returns | Notes |
|---|---|---|
| `net.log(msg)` | no return documented | Equivalent to `log.write('LuaNET', log.INFO, msg)`. |
| `net.trace(msg)` | no return documented | Equivalent to `log.write('LuaNET', log.TRACE, msg)`. |
| `net.dostring_in(state, string)` | `string` | Marked obsolete and unsafe in the vendor docs. Requires explicit `autoexec.cfg` allow-lists. |
| `net.send_chat(message, all)` | no return documented | Send to all or to coalition only. |
| `net.send_chat_to(message, to)` | no return documented | `to` can be a player id, `net.CHAT_ALL`, or `net.CHAT_TEAM`. |
| `net.recv_chat(message[, from])` | no return documented | `from = 0` means system. |
| `net.get_chat_history(from)` | `history, last_index` | `history` entries are `{abstime, side, playerName, message}`. |
| `net.load_mission(miz_filename)` | no return documented | Server only. Temporarily overrides the mission list. |
| `net.load_next_mission()` | `bool` | Server only. `false` means end of list. |
| `net.get_player_list()` | array of player ids | Connected players. |
| `net.get_my_player_id()` | `playerID` | Local player id. For the server this is currently `1`. |
| `net.get_server_id()` | `playerID` | Currently `1`. |
| `net.get_player_info(playerID)` | player info table or `nil` | Overload below returns a specific attribute. |
| `net.get_player_info(playerID, attrName)` | attribute value | Attribute names are listed below. |
| `net.kick(playerID, message)` | no return documented | Kick a player. |
| `net.get_stat(playerID, statID)` | integer | Stat ids are listed below. |
| `net.get_name(playerID)` | `string` | Same as `net.get_player_info(playerID, 'name')`. |
| `net.get_slot(playerID)` | `sideID, slotID` | Same as `net.get_player_info(playerID, 'side')`, `net.get_player_info(playerID, 'slot')`. |
| `net.set_slot(sideID, slotID)` | no return documented | Empty `slotID` moves the local player to spectators. |
| `net.force_player_slot(playerID, sideID, slotID)` | `boolean` | Server-side slot forcing. Empty `slotID` moves the player to spectators. |
| `net.set_name(playerID, name)` | no return documented | Obsolete. Works only locally. |
| `net.lua2json(value)` | `string` | Serialize a Lua value to JSON. |
| `net.json2lua(json_string)` | Lua value | Parse JSON into a Lua value. |
| `net.banlist_get()` | table | Server only. Array of active ban records. |
| `net.banlist_add(id, period, reason)` | `bool` | Server only. Also kicks the player. |
| `net.banlist_remove(ucid)` | `bool` | Server only. |
| `net.missionlist_get()` | table | Server only. Returns `listLoop`, `listShuffle`, `missionList`, and `current`. |
| `net.missionlist_append(miz_filename)` | `bool` | Server only. |
| `net.missionlist_delete(miz_index)` | `bool` | Server only. |
| `net.missionlist_move(old_index, new_index)` | `bool` | Server only. |
| `net.missionlist_set_shuffle(bool)` | no return documented | Server only. |
| `net.missionlist_set_loop(bool)` | no return documented | Server only. |
| `net.missionlist_run(miz_index)` | `bool` | Server only. |
| `net.missionlist_clear()` | `bool` | Server only. |

Additional `net.*` helpers observed in stock 2.9.24.20232 hook scripts:

| Function | Returns | Notes |
|---|---|---|
| `net.get_default_server_settings()` | settings table | Used by stock `Hooks/webGUI.lua` to seed and merge server settings. |
| `net.get_session_history(rowid[, min_timestamp, max_timestamp])` | `history, last_rowid` | Used by stock `Hooks/webGUI.lua` for web session history pagination. |
| `net.screenshot_request(playerID)` | result value | Used by stock `Hooks/webGUI.lua` to request player screenshots. |
| `net.screenshot_del(playerID, key)` | result value | Used by stock `Hooks/webGUI.lua` to delete stored screenshots. |
| `net.banlist_add_by_ucid(ucid, period, reason)` | result value | Used by stock `Hooks/webGUI.lua` as the preferred ban path when a UCID is known. |
| `net.resetJoinCooldownEndForPlayer(playerID)` | result value | Used by stock `Hooks/webGUI.lua`; implemented by the stock `multiplayerCoalitionBlocker.lua` hook callbacks. |
| `net.resetJoinCooldownEndForAll()` | result value | Used by stock `Hooks/webGUI.lua`; implemented by the stock `multiplayerCoalitionBlocker.lua` hook callbacks. |
| `net.hash_password(password)` | hash string | Used by stock `Hooks/webGUI.lua` before saving password-bearing server settings. |
| `net.start_server(settings)` | result value | Used by stock `Hooks/webGUI.lua` to launch the server with merged settings. |
| `net.stop_game()` | result value | Used by stock `Hooks/webGUI.lua` to stop the running server/game session. |
| `net.get_server_uptime()` | uptime value | Used by stock `Hooks/webGUI.lua` for status reporting. |
| `net.missionlist_get_installed_theatres()` | theatre list | Used by stock `Hooks/webGUI.lua` to enumerate installed maps. |

Documented `net.get_player_info()` attributes:

```lua
'id'
'name'
'side'    -- 0 spectators, 1 red, 2 blue
'slot'    -- slot id or ''
'ping'    -- milliseconds
'ipaddr'  -- server only
'ucid'    -- server only
```

Documented `net.get_stat()` ids:

```lua
net.PS_PING
net.PS_CRASH
net.PS_CAR
net.PS_PLANE
net.PS_SHIP
net.PS_SCORE
net.PS_LAND
net.PS_EJECT
```

### Hook callbacks

Hook scripts register callbacks with `DCS.setUserCallbacks(cb_table)` in current stock scripts. Older docs describe the same callback registration pattern as `Sim.setUserCallbacks(cb_table)`. Most callbacks do not return anything. The return-bearing callbacks are the connection/chat/slot filters at the end of the list.

Simulation and network callbacks:

| Callback | Returns | Notes |
|---|---|---|
| `onMissionLoadBegin()` | none | Mission load started. |
| `onMissionLoadProgress(progress, message)` | none | Load progress update. |
| `onMissionLoadEnd()` | none | Mission load finished. |
| `onSimulationStart()` | none | Simulation started. |
| `onSimulationStop()` | none | Simulation stopped. |
| `onSimulationFrame()` | none | Called every simulation frame. |
| `onSimulationPause()` | none | Simulation paused. |
| `onSimulationResume()` | none | Simulation resumed. |
| `onGameEvent(eventName, arg1, arg2, arg3, arg4)` | none | Event names are listed below. |
| `onNetConnect(localPlayerID)` | none | Multiplayer connection established. |
| `onNetMissionChanged(newMissionName)` | none | Mission changed. |
| `onNetMissionEnd()` | none | Mission ended. |
| `onNetDisconnect(reason_msg, err_code)` | none | Disconnect reason codes are listed below. |
| `onPlayerConnect(id)` | none | Remote player connected. |
| `onPlayerDisconnect(id, err_code)` | none | Never called for the local player id. |
| `onPlayerStart(id)` | none | Remote player entered simulation. |
| `onPlayerStop(id)` | none | Remote player left simulation. |
| `onPlayerChangeSlot(id)` | none | Player successfully changed slot. The vendor reference does not exclude the local player; local same-aircraft seat coverage and radio ordering still need proof. |
| `onPlayerTryConnect(addr, name, ucid, playerID)` | `true` or `false, reason` | Direct network callback. Return breaks the hook chain. |
| `onPlayerTrySendChat(playerID, msg, to)` | filtered message string | Returning `''` drops the message. Returning `nil` continues the chain. |
| `onPlayerTryChangeSlot(playerID, side, slotID)` | `true` or `false` | Direct network callback. |

Documented `onGameEvent()` names and argument meanings:

```lua
'friendly_fire'  -- playerID, weaponName, victimPlayerID
'mission_end'    -- winner, msg
'kill'           -- killerPlayerID, killerUnitType, killerSide, victimPlayerID, victimUnitType, victimSide, weaponName
'self_kill'      -- playerID
'change_slot'    -- playerID, slotID, prevSide
'connect'        -- playerID, name
'disconnect'     -- playerID, name, playerSide, reason_code
'crash'          -- playerID, unit_missionID
'eject'          -- playerID, unit_missionID
'takeoff'        -- playerID, unit_missionID, airdromeName
'landing'        -- playerID, unit_missionID, airdromeName
'pilot_death'    -- playerID, unit_missionID
```

Documented disconnect reason codes:

```lua
net.ERR_INVALID_ADDRESS
net.ERR_CONNECT_FAILED
net.ERR_WRONG_VERSION
net.ERR_PROTOCOL_ERROR
net.ERR_TAINTED_CLIENT
net.ERR_INVALID_PASSWORD
net.ERR_BANNED
net.ERR_BAD_CALLSIGN
net.ERR_TIMEOUT
net.ERR_KICKED
```

GUI callbacks:

```lua
onChatMessage(message, from)
onShowRadioMenu(a_h)
onShowPool()
onShowGameMenu()
onShowBriefing()
onShowChatAll()
onShowChatTeam()
onShowChatRead()
onShowMessage(a_text, a_duration)
onTriggerMessage(message, duration, clearView)
onRadioMessage(message, duration)
onRadioCommand(command_message)
```

## Export.lua lifecycle and `Lo*` APIs

In the hook environment, these functions are exposed under `Export.Lo*`. In `Export.lua` itself, the same APIs are called as global `Lo*` functions.

### Export lifecycle callbacks

| Callback | Returns | Notes |
|---|---|---|
| `LuaExportStart()` | none | Called once just before mission start. Initialize files or sockets here. |
| `LuaExportBeforeNextFrame()` | none | Called just before every simulation frame. Common place for `LoSetCommand(...)`. |
| `LuaExportOnHumanStart()` | none | Human-controlled unit spawned. |
| `LuaExportOnHumanStop()` | none | Human-controlled unit stopped or died. |
| `LuaExportAfterNextFrame()` | none | Called just after every simulation frame. Common place for `LoGet*()` reads. |
| `LuaExportStop()` | none | Called once just after mission stop. Clean up files and sockets here. |
| `LuaExportActivityNextEvent(t)` | next model time `tNext` | If `tNext == t`, the scheduled activity terminates. |

### Capability gates

KikiExport opens its TCP listener on `LuaExportStart`; initial script load only
registers hooks, avoiding socket inheritance by Export.lua autostart processes on
Windows. It closes the listener on `LuaExportStop` and retries failed startup every
five seconds while active. Mission start resets its ownship capability cache and
send throttle.
Its export callbacks isolate failures from previously registered callbacks so
other exporters continue running. The VAICOM panel and Export lifecycle ownership
and regression command are described in the
[Lua source guide](../../scripts/vaicom-lua/README.md#kiki-lifecycle-changes).

| Function | Returns | Gate |
|---|---|---|
| `LoIsObjectExportAllowed()` | `boolean` | World objects and object lookups. |
| `LoIsSensorExportAllowed()` | `boolean` | Radar, target, and threat systems. |
| `LoIsOwnshipExportAllowed()` | `boolean` | Ownship state such as IAS, engine, payload, and route data. |

The 2.9.24.20232 `Export.lua` comment block plus current Kiki usage support this coarse grouping:

- Object gated: `LoGetObjectById`, `LoGetWorldObjects`
- Sensor gated: `LoGetTWSInfo`, `LoGetTargetInformation`, `LoGetLockedTargetInformation`, `LoGetF15_TWS_Contacts`, `LoGetSightingSystemInfo`, `LoGetWingTargets`
- Ownship gated: most aircraft-state `LoGet*` calls
- Always available or observed outside the ownship gate: `LoGetPilotName`, `LoGetAltitude`, `LoGetNameByType`, `LoGeoCoordinatesToLoCoordinates`, `LoCoordinatesToGeoCoordinates`, `LoGetVersionInfo`, `LoGetModelTime`, `LoGetMissionStartTime`

### Always-available and ungated exports

| Function | Returns | Notes |
|---|---|---|
| `LoGetModelTime()` | `number` seconds | Current model time. |
| `LoGetMissionStartTime()` | `number` seconds | Mission start time. |
| `LoGetPilotName()` | `string` | Pilot/player name. |
| `LoGetNameByType(level1, level2, level3, level4)` | `string` | Human-readable name for a DCS weapon/type tuple. |
| `LoGetAltitude(x, z)` | `number` meters | The 2.9.24.20232 local snapshot comment block documents this as a 2-argument terrain-altitude query. See the ambiguity note below because Kiki also uses a zero-argument form. |
| `LoGetCameraPosition()` | camera pose table | Shape is shown below. |
| `LoSetCameraPosition(pos)` | no return documented | Set external camera pose. |
| `LoSetCommand(command[, value])` | no return documented | Send a simulation command. |
| `LoGeoCoordinatesToLoCoordinates(longitude_degrees, latitude_degrees)` | `{x, y, z}` | World coordinate conversion. |
| `LoLoCoordinatesToGeoCoordinates(x, z)` / `LoCoordinatesToGeoCoordinates(x, z)` | `{latitude, longitude}` | Installed `Scripts/Export.lua` uses doubled `Lo`; `API/Sim_ControlAPI.md` lists single `Lo`. Detect the actual runtime function rather than assuming either spelling is a typo. Verify the returned coordinate fields in a native capture. |
| `LoGetVersionInfo()` | version table | The 2.9.24.20232 local snapshot shows this in the executable example code and demonstrates fields such as `ProductName`, `FileVersion[1..4]`, and `ProductVersion[1..4]`, but does not give a dedicated API signature block for it. |

`LoGetCameraPosition()` returns:

```lua
{
    x = {x, y, z},
    y = {x, y, z},
    z = {x, y, z},
    p = {x, y, z}
}
```

### Ownship-gated exports documented in the 2.9.24.20232 local snapshot

Scalar or tuple returns:

| Function | Returns |
|---|---|
| `LoGetPlayerPlaneId()` | `number` |
| `LoGetIndicatedAirSpeed()` | `number` meters per second |
| `LoGetTrueAirSpeed()` | `number` meters per second |
| `LoGetAltitudeAboveSeaLevel()` | `number` meters |
| `LoGetAltitudeAboveGroundLevel()` | `number` meters |
| `LoGetAngleOfAttack()` | `number` radians |
| `LoGetAccelerationUnits()` | `{x, y, z}` in G |
| `LoGetVerticalVelocity()` | `number` meters per second |
| `LoGetMachNumber()` | `number` |
| `LoGetADIPitchBankYaw()` | `pitch, bank, yaw` in radians |
| `LoGetMagneticYaw()` | `number` radians |
| `LoGetGlideDeviation()` | `number` in `(-1, 1)` |
| `LoGetSideDeviation()` | `number` in `(-1, 1)` |
| `LoGetSlipBallPosition()` | `number` in `(-1, 1)` |
| `LoGetBasicAtmospherePressure()` | `number` mm Hg |
| `LoGetVectorVelocity()` | `{x, y, z}` |
| `LoGetAngularVelocity()` | `{x, y, z}` radians per second |
| `LoGetVectorWindVelocity()` | `{x, y, z}` |
| `LoGetWingTargets()` | table of `{x, y, z}` |
| `LoGetSnares()` | `{chaff, flare}` |

Structured returns:

| Function | Returns |
|---|---|
| `LoGetControlPanel_HSI()` | HSI table |
| `LoGetEngineInfo()` | engine info table |
| `LoGetRoute()` | route table |
| `LoGetNavigationInfo()` | navigation/ACS table |
| `LoGetMCPState()` | table of warning/failure booleans keyed by string |
| `LoGetSelfData()` | same shape as `LoGetObjectById()` but for own aircraft |
| `LoGetPayloadInfo()` | payload table |
| `LoGetMechInfo()` | mechanization table |
| `LoGetRadioBeaconsStatus()` | beacon-lock table |
| `LoGetWingInfo()` | vector of wingman state tables |

`LoGetControlPanel_HSI()` returns:

```lua
{
    ADF_raw,
    RMI_raw,
    Heading_raw,
    HeadingPointer,
    Course,
    BearingPointer,
    CourseDeviation
}
```

`LoGetEngineInfo()` returns:

```lua
{
    RPM = {left, right},
    Temperature = {left, right},
    HydraulicPressure = {left, right},
    FuelConsumption = {left, right},
    fuel_internal,
    fuel_external
}
```

`LoGetRoute()` returns:

```lua
{
    goto_point,
    route = {
        {
            this_point_num,
            world_point = {x, y, z},
            speed_req,
            estimated_time,
            next_point_num,
            point_action
        }
    }
}
```

`LoGetNavigationInfo()` returns:

```lua
{
    SystemMode = {master, submode},
    Requirements = {
        roll,
        pitch,
        speed,
        vertical_speed,
        altitude
    },
    ACS = {
        mode,
        autothrust
    }
}
```

`LoGetMCPState()` returns a string-keyed table. Documented keys include:

```lua
'LeftEngineFailure'
'RightEngineFailure'
'HydraulicsFailure'
'ACSFailure'
'AutopilotFailure'
'AutopilotOn'
'MasterWarning'
'LeftTailPlaneFailure'
'RightTailPlaneFailure'
'LeftAileronFailure'
'RightAileronFailure'
'CanopyOpen'
'CannonFailure'
'StallSignalization'
'LeftMainPumpFailure'
'RightMainPumpFailure'
'LeftWingPumpFailure'
'RightWingPumpFailure'
'RadarFailure'
'EOSFailure'
'MLWSFailure'
'RWSFailure'
'ECMFailure'
'GearFailure'
'MFDFailure'
'HUDFailure'
'HelmetFailure'
'FuelTankDamage'
```

`LoGetPayloadInfo()` returns:

```lua
{
    CurrentStation,
    Stations = {
        {
            container,
            weapon = {level1, level2, level3, level4},
            count
        }
    },
    Cannon = {
        shells
    }
}
```

`LoGetMechInfo()` returns:

```lua
{
    gear = {status, value, main = {left = {rod}, right = {rod}, nose = {rod}}},
    flaps = {status, value},
    speedbrakes = {status, value},
    refuelingboom = {status, value},
    airintake = {status, value},
    noseflap = {status, value},
    parachute = {status, value},
    wheelbrakes = {status, value},
    hook = {status, value},
    wing = {status, value},
    canopy = {status, value},
    controlsurfaces = {
        elevator = {left, right},
        eleron = {left, right},
        rudder = {left, right}
    }
}
```

`LoGetRadioBeaconsStatus()` returns:

```lua
{
    airfield_near,
    airfield_far,
    course_deviation_beacon_lock,
    glideslope_deviation_beacon_lock
}
```

`LoGetWingInfo()` returns a vector of wingman tables with fields such as:

```lua
{
    wingmen_id,
    wingmen_position,
    current_target,
    ordered_target,
    current_task,
    ordered_task
}
```

### Object- and sensor-gated exports with local shapes

| Function | Returns | Gate |
|---|---|---|
| `LoGetObjectById(id)` | object table | object export |
| `LoGetWorldObjects([kind])` | table of object tables keyed by object id | object export |
| `LoGetTargetInformation()` | table of target tables | sensor export |
| `LoGetLockedTargetInformation()` | table of target tables | sensor export |
| `LoGetSightingSystemInfo()` | sighting-system table | sensor export |
| `LoGetTWSInfo()` | TWS table | sensor export |

`LoGetObjectById()` returns:

```lua
{
    Name,
    Type = {level1, level2, level3, level4},
    Country,
    Coalition,
    CoalitionID,
    LatLongAlt = {Lat, Long, Alt},
    Heading,
    Pitch,
    Bank,
    Position = {x, y, z},
    UnitName,
    GroupName,
    Flags = {
        RadarActive,
        Human,
        Jamming,
        IRJamming,
        Born,
        AI_ON,
        Invisible,
        Static
    }
}
```

`LoGetTargetInformation()` and `LoGetLockedTargetInformation()` return target tables such as:

```lua
{
    ID,
    type = {level1, level2, level3, level4},
    country,
    position = {
        x = {x, y, z},
        y = {x, y, z},
        z = {x, y, z},
        p = {x, y, z}
    },
    velocity = {x, y, z},
    distance,
    convergence_velocity,
    mach,
    delta_psi,
    fim,
    fin,
    flags,
    reflection,
    course,
    isjamming,
    start_of_lock,
    forces = {x, y, z},
    updates_number,
    jammer_burned
}
```

`LoGetSightingSystemInfo()` returns:

```lua
{
    Manufacturer,
    LaunchAuthorized,
    ScanZone = {
        position = {
            azimuth,
            elevation,
            distance_manual,
            exceeding_manual
        },
        coverage_H = {min, max},
        size = {azimuth, elevation}
    },
    scale = {distance, azimuth},
    TDC = {x, y},
    radar_on,
    optical_system_on,
    ECM_on,
    laser_on,
    PRF = {current, selection}
}
```

`LoGetTWSInfo()` returns:

```lua
{
    Mode,
    Emitters = {
        {
            ID,
            Type = {level1, level2, level3, level4},
            Power,
            Azimuth,
            Priority,
            SignalType
        }
    }
}
```

### Kiki-observed exports beyond the 2.9.24.20232 local snapshot comment block

Newer installed DCS 2.9.31.29434 `Scripts/Export.lua` and the
[DCS 2.9.30 scripting notes](https://www.digitalcombatsimulator.com/en/news/changelog/release/2.9.30.28536/)
document `LoGetPlayerSeat()` as the active zero-based multicrew seat, requiring
ownship export permission. Hook/UI access uses the `Export` namespace under the
vendor control API. Check function availability, explicit permission, call
success and a nonnegative integer result; missing or restricted access is
unknown, never seat zero. This is a current-seat snapshot, not a change-event
ordering or queued-message provenance guarantee. The legacy cockpit `SEAT`
parameter appears in AH-64-specific radio selection and is not an F-14 fallback.

### Recorded ownship samples

DCS 2.9.31.29434, F-14B, was checked at two stationary ownship locations.
The runtime exposed `LoLoCoordinatesToGeoCoordinates(x,z)`, returning a table
with `latitude` and `longitude` in degrees. The single-`Lo` spelling alone did
not produce a usable position in the initial capture. The corrected exporter
used SHA-256 `cdcaca113d2e3c08027807e5ee32b06f0e54ea3d8de5a31df54bf69f77f8b7f9`.

| Location | Converted ownship position | Independent F10 display | Raw magnetic yaw (rad) | Core degrees / cockpit magnetic display |
| --- | --- | --- | --- | --- |
| Maykop-Khanskaya | 44.691121311497, 40.048552683367 | N44°41.467′ E040°02.913′ | 3.7286813224303 | 213.6377 / 214 |
| Nellis | 36.225686708598, -115.043336763 | N latitude minutes 13.541′, W115°02.600′; captured latitude degree 36 | 0.48571205535998 | 27.8293 / 028 |

Coordinates and headings agree at displayed rounding, without an additional
magnetic correction. Geographic conversion also closely matched self-data
`LatLongAlt`; altitude was deliberately left null because that comparison does
not independently establish MSL reference. Maykop captured 95 admitted telemetry
frames and 18 complete panel frames with no reported loss. Nellis captured 48
telemetry frames with no reported loss, but its broader bridge smoke test failed
the separate complete-panel-frame requirement (zero panel frames).

These are physical spot checks, not a native sweep through every heading or a
restricted-multiplayer test. Wraparound, invalid/missing accessor values, source
expiry and known stale player/session rejection have offline regression coverage.
The initial conversion failure also demonstrated unavailable position alongside
available heading. Neither sample establishes opaque native callback origin.
The [recording procedure](../tools/vaicom-live-test.md#ownship-accessor-recording)
describes how to reproduce bounded captures when source behavior changes.

The current Kiki export script uses a few `Lo*` calls that are either newer than the 2.9.24.20232 local snapshot comment block or documented differently there.

| Function | Observed use in Kiki | Notes |
|---|---|---|
| `LoGetRadarAltimeter()` | returns radar altitude used as feet | [../../scripts/dcs/KikiExport.lua](../../scripts/dcs/KikiExport.lua) treats this as an ownship-gated scalar and forwards it as `radar_alt_ft`. |
| `LoGetAltitude()` | called with zero arguments and converted from meters to feet | This conflicts with the 2.9.24.20232 local snapshot comment block, which documents `LoGetAltitude(x, z)` as a terrain query. Treat the zero-arg form as an observed behavior in Kiki, not a settled vendor contract. |

### APIs not confirmed by the 2.9.24.20232 `patched/Scripts` baseline

These functions were referenced in older docs or secondary local stubs during the rewrite, but they were not found in the 2.9.24.20232 `patched/Scripts` baseline itself. Treat them as unvalidated here unless another current stock script surface documents them:

- `LoGetAngleOfSideSlip()`
- `LoGetF15_TWS_Contacts()`
- `LoGetHeightWithObjects()`
- `LoGetFMData()`
- `LoGetWindAtPoint(...)`

## Kiki-used export subset

The Kiki telemetry bridge only needs a narrow export subset. This is the most useful quick-reference table when editing [../../scripts/dcs/KikiExport.lua](../../scripts/dcs/KikiExport.lua).

| Function | Raw return | Kiki field(s) |
|---|---|---|
| `LoGetIndicatedAirSpeed()` | meters per second | `indicated_airspeed_kt` after multiplying by `1.94384` |
| `LoGetVerticalVelocity()` | meters per second | `vertical_speed_fpm` after multiplying by `196.85` |
| `LoGetMachNumber()` | scalar | `mach_number` |
| `LoGetModelTime()` | seconds | `model_time_s` |
| `LoGetEngineInfo()` | engine info table | engine RPM, TIT, fuel flow, internal/external fuel, afterburner |
| `LoGetAccelerationUnits()` | `{x, y, z}` in G | `g_force` from `y` |
| `LoGetSelfData()` | object table | `heading_rad`, `aircraft_type` |
| `LoGetTrueAirSpeed()` | meters per second | `true_airspeed_ms` |
| `LoGetSlipBallPosition()` | scalar in `(-1, 1)` | `slip_ball` |
| `LoGetADIPitchBankYaw()` | `pitch, bank, yaw` | `pitch_rad`, `bank_rad` |
| `LoGetPayloadInfo()` | payload table | `weapon_stations`, `cannon_shells` |
| `LoGetNameByType()` | string | `weapon_name` for each populated station |
| `LoGetRadarAltimeter()` | scalar feet | `radar_alt_ft` |
| `LoGetPilotName()` | string | `pilot_name` |
| `LoGetMissionStartTime()` | seconds | `mission_start_s` |
| `LoGetAltitude()` | meters in current Kiki usage | `altitude_ft_fallback` after multiplying by `3.28084` |

Each associated Export capture replaces the previous armament readings.
`cannon_shells` distinguishes an observed zero from an unavailable or invalid
count (`null`). The current snapshot represents both missing station data and
an observed empty list as `[]`. Consumers cannot infer an unarmed aircraft
from that list alone. The [Core stores query](../ipc/core-rio.md) preserves
station presence separately from that snapshot. Legacy partial Lua updates
retain their merge behavior.

## Additional APIs observed in stock DCS and VAICOM cockpit/UI scripts

The older DCS hook and export docs do not cover the cockpit/UI APIs exposed to patched scripts such as the stock `RadioCommandDialogsPanel.lua` and `uiUtils.lua`, plus VAICOM-derived patches. These APIs matter because Kiki and VAICOM both have to reason about radio recipients, communicator selection, and cockpit device tuning.

| API | Observed return/behavior | Notes |
|---|---|---|
| `base.coalition.getServiceProviders(side, service)` | table of `Unit` objects | Used to locate ATC, AWACS, tanker, and JTAC/FAC service providers. |
| `unit:getCommunicator()` | `Communicator` object or `nil` | Observed in stock `Scripts/UI/uiUtils.lua` and used to inspect recipient radio state. |
| `communicator:getFrequency([index])` | frequency in Hz | Indexed multitransceiver usage appears in stock `RadioCommandDialogsPanel.lua`. |
| `communicator:getModulation([index])` | modulation code | Indexed modulation checks appear in stock `RadioCommandDialogsPanel.lua`. |
| `communicator:getFrequenciesModulations()` | table | Used for radio tuning decisions in stock `RadioCommandDialogsPanel.lua` and VAICOM-derived scripts. |
| `communicator:hasTransiver()` | `boolean` | The API name is spelled `Transiver` in the observed scripts. |
| `communicator:countTransivers()` | integer | Used for multitransceiver iteration in stock `RadioCommandDialogsPanel.lua`. |
| `base.GetDevice(id)` | cockpit device object or `nil` | Central entrypoint for radio and intercom devices in stock DCS UI scripts and VAICOM patches. |
| `device:is_on()` | `boolean` | Used in stock `RadioCommandDialogsPanel.lua` to reject powered-off radios. |
| `device:get_frequency()` | frequency in Hz | Used in stock `RadioCommandDialogsPanel.lua` for actual tuned frequency checks. |
| `device:get_modulation()` | modulation code | Used in stock `RadioCommandDialogsPanel.lua` to compare AM vs FM tuning. |
| `device:is_frequency_in_range(hz)` | `boolean` | Used in stock `RadioCommandDialogsPanel.lua` before calling `set_frequency()`. |
| `device:set_frequency(hz)` | truthy on success in observed scripts | Used in stock `RadioCommandDialogsPanel.lua` and VAICOM-derived scripts. |
| `device:set_modulation(mod)` | truthy on success in observed scripts | Used in stock `RadioCommandDialogsPanel.lua` and VAICOM-derived scripts. |
| `device:set_channel(channel)` | truthy on success in observed scripts | Used in stock `RadioCommandDialogsPanel.lua` when preset tuning is available. |
| `device:performClickableAction(cmd, value)` | no return shape documented locally | Used for AIRIO/Jester and other clickable-cockpit automation. |
| `device:get_argument_value(arg)` | numeric draw-argument value | Used to read cockpit state from patched UI scripts. |
| `base.GetDevice(intercomId):is_communicator_available(id)` | `boolean` | Used in stock `RadioCommandDialogsPanel.lua` to determine which radios are available through the intercom. |
| `base.GetDevice(intercomId):make_setup_for_communicator(id)` | `boolean` in observed use | Used in stock `RadioCommandDialogsPanel.lua` before switching radios. |
| `base.GetDevice(intercomId):set_communicator(id)` | side effect, no return documented | Used in stock `RadioCommandDialogsPanel.lua` to set the active communicator. |
| `base.GetDevice(intercomId):easy_comm_override(id)` | `boolean` in observed use | Used in stock `RadioCommandDialogsPanel.lua` in Easy Comms paths. |
| `base.world.addEventHandler(handler)` | side effect, no return documented | Registers a world event handler from the cockpit/UI state. |
| `base.missionCommands.doAction(action)` | side effect, no return documented | Used by VAICOM to execute DCS command-dialog actions. |
| `onMsgStart(pMessage, pRecepient, text)` | callback, no return | Radio-message begin callback in patched dialog scripts. |
| `onMsgFinish(pMessage, pRecepient, text)` | callback, no return | Radio-message end callback in patched dialog scripts. |

These shapes are inferred from stock DCS UI scripts plus local VAICOM usage rather than from the older hook/export docs. Treat them as working integration knowledge, not a stability guarantee.

## Fixed navigation source qualification

Heatblur's [legacy mission-editor instructions](https://f14.manuals.heatblur.se/dcs/mission_editor.html)
describe initial numbered waypoints, the landing waypoint as Home Base, and
separately named navigation target points. These initialization rules do not
establish exported route-index correspondence or CAP/Jester edit synchronization.
The [radar interface manual](https://f14.manuals.heatblur.se/f14ab/systems/radar/interface.html)
also distinguishes mission bullseye initialization from an edited cockpit YY point.

The installed DCS 2.9.31.29434 `Scripts/Export.lua` describes local route
`world_point` coordinates in meters and can include approach routes. It gives no
F-14-specific live label guarantee. Installed `Scripts/Speech/common.lua` uses the
own-coalition main reference accessor, while `Scripts/UI/BriefingDialog.lua` reads
terrain airdrome reference points. `Scripts/UI/DTC_manager/DTC_manager_PanelCommon.lua`
uses the terrain meter-to-latitude/longitude converter. These are source observations
in their respective environments, not proof of Export/panel access in a running mission.

A bounded legacy F-14 recording on DCS 2.9.31.29434 observed own-coalition
bullseye access and terrain airfield/converter access in the panel environment.
Its separate 120-second producer smoke passed telemetry and complete panel-state
admission, with two gap/loss observations. The route probe repeatedly reported
the expected route table unavailable while the API existed; no fixed-point
candidates or coordinate edit were obtained. Diagnostics reached their finite
2,000-event cap, so later coverage is incomplete. This does not establish the
exact route failure cause or behavior of every variant/mission. Production marks
the unavailable route source explicitly. Native codec/association fixtures validate normalized bullseye and
airfield publications independently, without turning partial native source access
into a claim that every output coordinate/label was compared in the cockpit.

On legacy F-14B, Export diagnostics read the selected CAP slot's coordinates
from the TID via `list_indication(4)`. DCS-BIOS CAP category and selection lights
identify the readout slot independently of the steering destination. A Sinai
WAY PT 2 latitude edit and restore appeared in TID readback through both CAP and
Jester. In the cockpit checks on routes that began with a departure point,
the following `Turning Point` entries populated WAY PT slots in order, starting
with WAY PT 1. For routes that begin with a `Turning Point`, the cockpit mapping
of that first entry remains unverified. Named FP, IP, DP, HA and ST slots
corresponded to the player group's `NavTargetPoints[].text_comment`.
HB is an independent stored slot whose
initial source varies by mission. Preserve the mission initial value and each
timestamped cockpit observation separately. Legacy A/B share the proposed
handling; live measurements cover F-14B. [Slot and edit evidence](https://github.com/ryumiel/kiki/issues/741)
and [synchronized Elvis54 readouts](https://github.com/ryumiel/kiki/issues/741#issuecomment-7437576969).

The radio panel can resolve the current player through `data.pUnit` and find
the matching aircraft group in `base.env.mission.coalition`. In the Elvis54
F-14B recording the group was Elvis5. Its two route records and five named
points matched the loaded mission archive at the logged map-coordinate
precision. The departure coordinate matched the cockpit HB in this scenario.
For the seven populated slots, converting the plan to geographic coordinates
permitted comparison with the TID at its displayed precision of 0.1 arcminute.
The panel supplies the initial plan. Only a qualified TID slot readback can
establish the cockpit value after a CAP or Jester edit.
See the [panel and cockpit comparison](https://github.com/ryumiel/kiki/issues/1010).

The DCS terrain module exposes fixed TACAN and VORTAC records through
`terrain.getBeacons()`. Kiki's radio panel includes bounded station records
with the registered F-14 mission plan when the terrain supplies them. The
fields describe channel, band, catalog callsign, geographic position and
antenna elevation in metres when provided. A tuned channel and catalog
callsign alone cannot establish which station the cockpit is receiving.
The Marianas recording established the CRUISE distance transition when
switching between DEST and TACAN. Its received identifier remains unknown.
[Marianas replay evidence](https://github.com/ryumiel/kiki/issues/1009)

The [bounded recording procedure](../tools/vaicom-live-test.md#fixed-navigation-source-recording)
separates raw candidates and actual source availability from verified cockpit labels.
An unavailable API or unmatched special point stays unavailable. Terrain reference
points do not imply thresholds or operational availability, and a planned carrier
waypoint does not give the carrier's current position.

## Known Mismatches and Rules of Thumb

- Use Lua 5.1 assumptions in tooling even though some ED/Hoggit pages link newer Lua manuals as generic language references.
- Treat the mission scripting environment, hook environment, export environment, and cockpit/UI patch environment as separate states.
- For current hook behavior, prefer the stock 2.9.24.20232 `patched/Scripts/Hooks/` files over the older `Sim.*` hook reference. The live hook surface in those scripts is `DCS.*`, with additional `net.*` helpers not covered by the older reference.
- Do not rely on `LoGetAltitude()` having only one signature. The 2.9.24.20232 local snapshot comment block documents a 2-argument terrain query, while Kiki currently uses a zero-argument ownship-altitude form.
- Coordinate-converter naming differs between installed Export.lua comments and the control API list. KikiExport detects the exposed function and traces its selected name; missing/failed conversion remains unavailable. See the [ownship recording procedure](../tools/vaicom-live-test.md#ownship-accessor-recording).
- Do not treat older docs or secondary stubs as proof that an export API exists in the current stock build. In this baseline, `LoGetAngleOfSideSlip`, `LoGetF15_TWS_Contacts`, `LoGetHeightWithObjects`, `LoGetFMData`, and `LoGetWindAtPoint` were not found in `patched/Scripts/`.
- Do not write `fn and fn() or true` around `LoIsOwnshipExportAllowed()` or similar capability probes. In Lua, an actual `false` return value will fall through to `true`. KikiExport uses `pcall()` plus explicit comparison instead.
- Device and communicator APIs are real and useful, but they are surfaced through cockpit/UI scripts and are not covered by the older DCS hook and export docs.

## Related Docs

- [vaicom-and-dcs.md](vaicom-and-dcs.md)
- [../ipc/vaicom-dcs-udp.md](../ipc/vaicom-dcs-udp.md)
- [../arch/dcs-data-source-implementation.md](../arch/dcs-data-source-implementation.md)
- [../../scripts/dcs/KikiExport.lua](../../scripts/dcs/KikiExport.lua)
- [references/README.md](references/README.md)
