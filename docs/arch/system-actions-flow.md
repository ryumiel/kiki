# System Actions Flow

> **Status:** Partially implemented
> **Scope:** Supporting implementation notes for allowlisted `SYS.*` actions
> **Related spec:** [../specs/system-actions.md](../specs/system-actions.md)

This note captures the runtime flow, config surfaces, and integration points
behind system actions. The pilot-facing behavior is defined in
[../specs/system-actions.md](../specs/system-actions.md).

## Architecture

```mermaid
flowchart LR
  Caller["ToolRequest caller: POST /v1/command on kiki-api, or a tool_request envelope on the Core WS"] --> Request[SYS.* ToolRequest]
  Request --> Bridge[ToolBridge in kiki-runtime]
  Config[SystemConfig<br/>kill switch + cooldowns] --> Bridge
  Bridge -->|SYS.RESET_SEAT_POSITION| Seat[Windows F12 keypress path]
  Bridge -->|SYS.TOGGLE_PERF_OVERLAY| Overlay[Current placeholder handler]
  Bridge -->|blocked_reason| Response[ToolResponse]
  Seat --> Response
  Overlay --> Response
```

## Config Surface

`SystemConfig` currently exposes only the runtime state that actually exists in `crates/kiki-runtime/src/tool_bridge.rs`:

- `kill_switch_enabled`: global stop for all `SYS.*` execution
- `cooldowns`: per-intent cooldown map, currently 5s for `SYS.RESET_SEAT_POSITION` and 1s for `SYS.TOGGLE_PERF_OVERLAY`

There is no implemented confirmation map or configurable key-binding surface yet.

## Core Execution Path

Implementation responsibilities today:

- enforce the kill switch before execution
- enforce per-action cooldowns
- keep execution limited to the allowlisted `SYS.*` intents from `kiki_core::contracts::SYSTEM_INTENTS`, generated from the `system` list in `contracts/intent-export-metadata.json`
- route reset-seat and overlay-toggle actions through separate platform paths

Implemented action paths:

- `SYS.RESET_SEAT_POSITION` sends a hardcoded `VK_F12` press and release on Windows
- `SYS.TOGGLE_PERF_OVERLAY` currently logs a placeholder path and returns success without desktop IPC

## Rio Recognition Surface

`rio` does not expose system actions. Its only advertised conversation tool is `execute_comm` (`rio/src/conversation/tools.ts`), so no voice path reaches `SYS.*` today; the callers in the diagram above are the only entry points.

## Platform Notes

- `SYS.RESET_SEAT_POSITION` currently maps to a Windows keypress path.
- `SYS.TOGGLE_PERF_OVERLAY` is reserved but not yet wired to a real overlay IPC path.
- The implementation remains intentionally narrow so `SYS.*` does not become a general-purpose automation channel.

## Known Gaps vs Spec

- Normal runtime construction initializes the kill switch to disabled and exposes no control to
  change it. The [ToolBridge component](../../crates/kiki-runtime/src/tool_bridge.rs) has a setter
  and rejection tests, but ordinary HTTP/WebSocket requests cannot qualify the enabled branch.

- Seat-reset confirmation is defined in the spec but not implemented in the runtime.
- The runtime does not currently expose configurable key bindings for system actions.
- Overlay toggle is still a placeholder implementation, so pilot-facing overlay control remains incomplete.

## Dependencies

```toml
[target.'cfg(windows)'.dependencies]
winapi = { version = "0.3", features = ["winuser"] }
```

## Related Docs

- [../specs/system-actions.md](../specs/system-actions.md) — pilot-facing behavior
- [../arch/overview.md](../arch/overview.md) — system topology
