# System Actions

> Status: partially implemented (direct cooldown and Windows seat-reset paths exist; kill-switch rejection has component coverage but no production control; voice triggers, confirmation, and the overlay toggle are planned)
> Scope: intended pilot-facing behavior for allowlisted system actions

This spec defines the pilot-facing behavior for Kiki's allowlisted `SYS.*`
actions. These actions reduce VR friction without expanding Kiki into a general
OS automation surface.

## Supported Actions

### SYS.RESET_SEAT_POSITION

| Field | Value |
|-------|-------|
| Intent ID | `SYS.RESET_SEAT_POSITION` |
| Purpose | Recenter the pilot view to correct VR headset drift |
| Trigger phrases | Planned: "reset seat", "recenter", "reset position" (no voice path is wired today) |
| Confirmation | Planned: required by default; not implemented (the runtime has no confirmation state) |
| Cooldown | 5 seconds |
| User-visible outcome | Kiki recenters the current seat or headset view |

Planned interaction (not implemented):

```text
Pilot: "Reset seat position"
AI: "Reset seat position? Say 'confirm' or 'cancel'"
Pilot: "Confirm"
AI: "Resetting seat position"
AI: "Done"
```

### SYS.TOGGLE_PERF_OVERLAY

| Field | Value |
|-------|-------|
| Intent ID | `SYS.TOGGLE_PERF_OVERLAY` |
| Purpose | Show or hide the performance overlay |
| Trigger phrases | Planned: "hide overlay", "show overlay", "toggle overlay" (no voice path is wired today) |
| Confirmation | Not required by default |
| Cooldown | 1 second |
| User-visible outcome | Planned: the performance overlay toggles and Kiki confirms the new state (not implemented; see [runtime flow](../arch/system-actions-flow.md#core-execution-path)) |

Planned interaction (not implemented):

```text
Pilot: "Hide overlay"
AI: "Overlay hidden"
```

## Safety Rules

- Only explicitly allowlisted `SYS.*` actions may execute.
- A global kill switch must be able to block all `SYS.*` actions.
- Cooldowns apply per action to prevent spam or repeated accidental triggers.
- Actions requiring confirmation must not execute until the pilot confirms (planned; no action requires confirmation at runtime today).
- These actions do not imply a general-purpose command or scripting interface.

## Confirmation Rules

Confirmation is part of the intended product behavior, not a UI-only embellishment. It is not implemented yet: the runtime has no pending-confirmation state, so the rules below are planned behavior.

- `SYS.RESET_SEAT_POSITION` requires an explicit confirm or cancel step by default.
- `SYS.TOGGLE_PERF_OVERLAY` executes immediately by default.
- Confirmation policy may be implementation-configurable, but any configuration must preserve the allowlist and kill-switch rules.

State model:

```text
IDLE -> PENDING_CONFIRMATION -> EXECUTED
                |
                -> CANCELLED
```

## Kill Switch Behavior

When the kill switch is enabled:

- all `SYS.*` actions are blocked
- the system should provide clear pilot feedback that the kill switch is active
- disabling the kill switch is a separate control path from normal action execution

## Verification Expectations

Current normal-runtime qualification can exercise cooldowns through direct requests.
On Windows, direct seat-reset requests can also be qualified using the normal runtime; see
[the implemented action path](../arch/system-actions-flow.md#core-execution-path).
Verify actual recentering in DCS separately from a successful request response.

Current direct-request expectations:

- Seat reset recenters the current view when the kill switch is off (manual Windows qualification).
- Cooldowns block repeated rapid invocations.

Component qualification:

- Kill-switch rejection is implemented and tested at the `ToolBridge` boundary, but no production
  control currently enables it; see [runtime qualification limits](../arch/system-actions-flow.md#known-gaps-vs-spec).

Planned runtime, voice, and interaction acceptance:

- An exposed kill-switch control blocks both supported actions when enabled.
- "Reset seat" invokes recentering through voice.
- "Toggle overlay" changes the performance overlay visibility when the kill switch is off.
- Confirmation is enforced for seat reset.

## Related Docs

- [../arch/system-actions-flow.md](../arch/system-actions-flow.md) — runtime flow and integration notes
- [../arch/overview.md](../arch/overview.md) — system topology
- [../../contracts/tool-request.schema.json](../../contracts/tool-request.schema.json) — request contract surface
