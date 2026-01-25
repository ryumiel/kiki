# Plan: Split DCS Connections (Hook & Export)

## Context
User proposes separating connections:
1.  **Hook (GameGUI)**: `source="dcs_hook"`. Handles mission events (Load/Stop), GUI state.
2.  **Export (Sim)**: `source="dcs_export"`. Handles cockpit interaction (`Input`, `GetDevice`, `Lo*`).

This removes the need for `net.dostring_in` bridging and allows each environment to do what it does best natively.

**Oracle Review Findings**:
- **Dual Connections**: "Working well beats optimal". Best approach for this use case.
- **Robustness**: Mandatory handshake with `role` field. Newest connection wins per role.
- **Protocol**: Newline-delimited JSON. Request/Response with correlation IDs.
- **Routing**: Explicit `active_hook_tx` and `active_export_tx`.

## Objectives
1.  **Dual Connection Support in Core**:
    - Update `DcsLuaServer` to handle multiple distinct connections.
    - Identify them by `source` (or `role`) field in handshake.
    - Route commands based on capability (e.g., `Input` commands -> Export, `Mission` commands -> Hook).

2.  **Refactor Scripts**:
    - `JarvisHook.lua`: Retain connection logic, strip Input/Device logic.
    - `Jarvis.lua`: Add full TCP client logic (copy from Hook), implement Input/Device logic.

## Tasks

- [x] 1. Update Core (`DcsLuaServer`)
    - Handle multiple active connections.
    - Store `active_hook_tx` and `active_export_tx`.
    - Route `DcsCommand` based on type:
        - `CommSend`, `DeviceAction`, `JesterCommand` -> **Export**.
        - `QueryState` -> **Hook** (mostly, though radio/carrier info might be Export). *Decision: Route Query based on sub-type? Or just default to Export for Sim data?*
        - *Simpler*: Broadcast to both? Or explicit routing. Explicit is safer.

- [x] 2. Update `Jarvis.lua` (Export)
    - Add `socket` require.
    - Add connection loop (similar to Hook).
    - Implement `processCommand` for Input/Device actions.
    - Handshake as `source="dcs_export"`.

- [x] 3. Update `JarvisHook.lua` (Hook)
    - Remove Input/Device logic.
    - Keep Mission/GUI events.
    - Handshake as `source="dcs_hook"`.

## Verification
- **Core Logs**: Show "DCS connected from ... (hook)" and "DCS connected from ... (export)".
- **Functionality**: "Ground Power On" works (routed to Export). Mission Load works (routed from Hook).
