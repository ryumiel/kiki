# System Actions Flow

> **Status:** Implemented
> **Scope:** Supporting implementation notes for allowlisted `SYS.*` actions
> **Related spec:** [../specs/system-actions.md](../specs/system-actions.md)

This note captures the runtime flow, config surfaces, and integration points
behind system actions. The pilot-facing behavior is defined in
[../specs/system-actions.md](../specs/system-actions.md).

## Architecture

```text
┌─────────────────────────────────────────────────────────────────┐
│                     System Actions Flow                        │
├─────────────────────────────────────────────────────────────────┤
│                                                                 │
│  Voice: "reset seat"                                           │
│           │                                                     │
│           ▼                                                     │
│  ┌─────────────────┐                                           │
│  │  Agent Service  │                                           │
│  │  Intent: SYS.*  │                                           │
│  └────────┬────────┘                                           │
│           │                                                     │
│           ▼                                                     │
│  ┌─────────────────┐     ┌─────────────────┐                   │
│  │  Rust Core      │     │  Config         │                   │
│  │  ToolBridge     │◄────│  - kill_switch  │                   │
│  │                 │     │  - confirmations│                   │
│  └────────┬────────┘     └─────────────────┘                   │
│           │                                                     │
│           ├──────────────────────────────────┐                 │
│           │                                  │                 │
│           ▼                                  ▼                 │
│  ┌─────────────────┐              ┌─────────────────┐          │
│  │  OS Executor    │              │  Overlay IPC    │          │
│  │  (keypress)     │              │  (show/hide)    │          │
│  └─────────────────┘              └─────────────────┘          │
│                                                                 │
└─────────────────────────────────────────────────────────────────┘
```

## Config Surface

```rust
pub struct SystemConfig {
    pub kill_switch_enabled: bool,
    pub require_confirmation: HashMap<String, bool>,
    pub cooldowns: HashMap<String, Duration>,
    pub key_bindings: HashMap<String, KeySequence>,
}

impl Default for SystemConfig {
    fn default() -> Self {
        let mut require_confirmation = HashMap::new();
        require_confirmation.insert("SYS.RESET_SEAT_POSITION".to_string(), true);
    require_confirmation.insert("SYS.TOGGLE_PERF_OVERLAY".to_string(), false);

        let mut cooldowns = HashMap::new();
        cooldowns.insert("SYS.RESET_SEAT_POSITION".to_string(), Duration::from_secs(5));
    cooldowns.insert("SYS.TOGGLE_PERF_OVERLAY".to_string(), Duration::from_secs(1));

        let mut key_bindings = HashMap::new();
        key_bindings.insert("SYS.RESET_SEAT_POSITION".to_string(), KeySequence::single(VK_F12));

        Self {
            kill_switch_enabled: false,
            require_confirmation,
            cooldowns,
            key_bindings,
        }
    }
}
```

## Core Execution Path

```rust
impl ToolBridge {
    pub fn execute_system_action(&self, intent: &str) -> ToolResponse {
        if self.config.kill_switch_enabled {
            return ToolResponse::blocked("KILL_SWITCH_ENABLED", "System kill switch is active");
        }

        if let Some(last) = self.last_execution.get(intent) {
            if last.elapsed() < self.config.cooldowns.get(intent).unwrap_or(&Duration::ZERO) {
                return ToolResponse::blocked("COOLDOWN_ACTIVE", "Please wait before retrying");
            }
        }

        match intent {
            "SYS.RESET_SEAT_POSITION" => self.reset_seat_position(),
          "SYS.TOGGLE_PERF_OVERLAY" => self.toggle_overlay(),
            _ => ToolResponse::blocked("INTENT_NOT_ALLOWLISTED", "Unknown system action"),
        }
    }
}
```

Implementation responsibilities:

- enforce the kill switch before execution
- enforce per-action cooldowns
- keep execution limited to the allowlisted `SYS.*` intents
- route reset-seat and overlay-toggle actions through separate platform paths

## Agent Recognition Surface

```typescript
export const SYSTEM_INTENTS = [
  {
    id: "SYS.RESET_SEAT_POSITION",
    patterns: [
      /reset\s*(my\s*)?(seat|view|position)/i,
      /recenter/i,
      /re-?center/i,
    ],
    slots: [],
    confirmation_prompt: "Reset seat position?"
  },
  {
    id: "SYS.TOGGLE_PERF_OVERLAY",
    patterns: [
      /(hide|show|toggle)\s*(the\s*)?overlay/i,
      /overlay\s*(on|off)/i,
    ],
    slots: [],
    confirmation_prompt: null
  }
];
```

## Platform Notes

- `SYS.RESET_SEAT_POSITION` currently maps to a Windows keypress path.
- `SYS.TOGGLE_PERF_OVERLAY` currently maps to overlay IPC.
- The implementation remains intentionally narrow so `SYS.*` does not become a general-purpose automation channel.

## Dependencies

```toml
[target.'cfg(windows)'.dependencies]
winapi = { version = "0.3", features = ["winuser"] }
```

## Related Docs

- [../specs/system-actions.md](../specs/system-actions.md) — pilot-facing behavior
- [../arch/overview.md](../arch/overview.md) — system topology
