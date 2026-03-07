# System Actions

> Status: implemented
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
| Trigger phrases | "reset seat", "recenter", "reset position" |
| Confirmation | Required by default; implementation may make this configurable |
| Cooldown | 5 seconds |
| User-visible outcome | Kiki recenters the current seat or headset view |

Expected interaction:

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
| Trigger phrases | "hide overlay", "show overlay", "toggle overlay" |
| Confirmation | Not required by default |
| Cooldown | 1 second |
| User-visible outcome | The performance overlay toggles and Kiki confirms the new state |

Expected interaction:

```text
Pilot: "Hide overlay"
AI: "Overlay hidden"
```

## Safety Rules

- Only explicitly allowlisted `SYS.*` actions may execute.
- A global kill switch must be able to block all `SYS.*` actions.
- Cooldowns apply per action to prevent spam or repeated accidental triggers.
- Actions requiring confirmation must not execute until the pilot confirms.
- These actions do not imply a general-purpose command or scripting interface.

## Confirmation Rules

Confirmation is part of the product behavior, not a UI-only embellishment.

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

- "Reset seat" recenters the current view when the kill switch is off.
- "Toggle overlay" changes the performance overlay visibility when the kill switch is off.
- Confirmation is enforced for seat reset.
- Cooldowns block repeated rapid invocations.
- Kill switch blocks both supported actions.

## Related Docs

- [../arch/system-actions-flow.md](../arch/system-actions-flow.md) — runtime flow and integration notes
- [../arch/overview.md](../arch/overview.md) — system topology
- [../../contracts/tool-request.schema.json](../../contracts/tool-request.schema.json) — request contract surface
