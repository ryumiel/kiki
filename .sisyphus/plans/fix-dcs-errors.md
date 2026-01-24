# Plan: Fix DCS Integration Errors

## Context
User encountered errors during real DCS testing:
1.  **Lua Error**: `attempt to index global 'timer' (a nil value)` in `JarvisHook.lua`. This confirms `timer` API is unavailable in GameGUI environment.
2.  **Core Error**: `Address already in use` (10048). Indicates zombie processes or port conflicts.

## Objectives
1.  Refactor `JarvisHook.lua` to remove `timer` dependency.
2.  Implement a frame-based execution queue for key sequences using `socket.gettime()`.
3.  Provide instructions to clear zombie processes.

## Tasks

- [x] 1. Refactor `scripts/dcs/JarvisHook.lua`
    - Remove `timer.scheduleFunction` usage.
    - Implement `commandQueue` table.
    - Add `jarvis.queueKeyAction(keyCode, isDown, executeTime)` function.
    - Update `jarvis.sendCommKeySequence` to push actions to queue instead of scheduling timers.
    - Add `jarvis.processCommandQueue()` to check `socket.gettime()` and execute pending actions.
    - Call `jarvis.processCommandQueue()` inside `jarvis.onFrame`.

- [x] 2. Update Documentation / Instructions
    - Add troubleshooting step to `AGENTS.md` or output regarding "Address in use" errors.
    - Command to kill zombies: `taskkill /F /IM naval-aviation-core.exe` / `taskkill /F /IM bun.exe`.

## Verification
- **Lua**: User tests in DCS. Success = No script errors in `dcs.log` and menu opens.
- **Core**: User restarts core. Success = "Server listening" without bind errors.
