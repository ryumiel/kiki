# Design: System Actions

> **Status:** Implemented
> **Implementation:** `crates/kiki-core/src/tool_bridge.rs`, `rio/`
> **Priority:** MEDIUM
> **Component:** crates/kiki-core/src/tool_bridge.rs, rio/

## Problem

VR pilots need hands-free control of common system functions:
1. **Seat Position Reset** - VR headset drift fix
2. **Overlay Toggle** - Show/hide the companion overlay

These must be:
- Voice-activated with confirmation
- Allowlisted (no arbitrary commands)
- Have a global kill switch

## System Actions Catalog

### SYS.RESET_SEAT_POSITION

| Field | Value |
|-------|-------|
| Intent ID | `SYS.RESET_SEAT_POSITION` |
| Trigger Phrases | "reset seat", "recenter", "reset position" |
| Confirmation | Required (configurable) |
| Cooldown | 5 seconds |
| Implementation | Send F12 key to SteamVR/OpenXR |

**Voice Flow:**
```
Pilot: "Reset seat position"
AI: "Resetting seat position"
[Executes F12 or equivalent]
AI: "Done"
```

### SYS.TOGGLE_OVERLAY

| Field | Value |
|-------|-------|
| Intent ID | `SYS.TOGGLE_OVERLAY` |
| Trigger Phrases | "hide overlay", "show overlay", "toggle overlay" |
| Confirmation | Not required |
| Cooldown | 1 second |
| Implementation | IPC to desktop client |

**Voice Flow:**
```
Pilot: "Hide overlay"
[Overlay fades out]
AI: "Overlay hidden"
```

## Architecture

```
┌─────────────────────────────────────────────────────────────────┐
│                     System Actions Flow                          │
├─────────────────────────────────────────────────────────────────┤
│                                                                  │
│  Voice: "reset seat"                                            │
│           │                                                      │
│           ▼                                                      │
│  ┌─────────────────┐                                            │
│  │  Agent Service  │                                            │
│  │  Intent: SYS.*  │                                            │
│  └────────┬────────┘                                            │
│           │                                                      │
│           ▼                                                      │
│  ┌─────────────────┐     ┌─────────────────┐                    │
│  │  Rust Core      │     │  Config         │                    │
│  │  ToolBridge     │◄────│  - kill_switch  │                    │
│  │                 │     │  - confirmations│                    │
│  └────────┬────────┘     └─────────────────┘                    │
│           │                                                      │
│           ├──────────────────────────────────┐                  │
│           │                                  │                  │
│           ▼                                  ▼                  │
│  ┌─────────────────┐              ┌─────────────────┐           │
│  │  OS Executor    │              │  Overlay IPC    │           │
│  │  (keypress)     │              │  (show/hide)    │           │
│  └─────────────────┘              └─────────────────┘           │
│                                                                  │
└─────────────────────────────────────────────────────────────────┘
```

## Implementation

### Config (crates/kiki-core/src/config.rs)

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
        require_confirmation.insert("SYS.TOGGLE_OVERLAY".to_string(), false);
        
        let mut cooldowns = HashMap::new();
        cooldowns.insert("SYS.RESET_SEAT_POSITION".to_string(), Duration::from_secs(5));
        cooldowns.insert("SYS.TOGGLE_OVERLAY".to_string(), Duration::from_secs(1));
        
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

### ToolBridge Extension (crates/kiki-core/src/tool_bridge.rs)

```rust
impl ToolBridge {
    pub fn execute_system_action(&self, intent: &str) -> ToolResponse {
        // Check kill switch
        if self.config.kill_switch_enabled {
            return ToolResponse::blocked("KILL_SWITCH_ENABLED", "System kill switch is active");
        }
        
        // Check cooldown
        if let Some(last) = self.last_execution.get(intent) {
            if last.elapsed() < self.config.cooldowns.get(intent).unwrap_or(&Duration::ZERO) {
                return ToolResponse::blocked("COOLDOWN_ACTIVE", "Please wait before retrying");
            }
        }
        
        match intent {
            "SYS.RESET_SEAT_POSITION" => self.reset_seat_position(),
            "SYS.TOGGLE_OVERLAY" => self.toggle_overlay(),
            _ => ToolResponse::blocked("INTENT_NOT_ALLOWLISTED", "Unknown system action"),
        }
    }
    
    fn reset_seat_position(&self) -> ToolResponse {
        // Windows: Send F12 key
        #[cfg(windows)]
        {
            use winapi::um::winuser::{keybd_event, VK_F12, KEYEVENTF_KEYUP};
            unsafe {
                keybd_event(VK_F12 as u8, 0, 0, 0);
                keybd_event(VK_F12 as u8, 0, KEYEVENTF_KEYUP, 0);
            }
        }
        ToolResponse::executed()
    }
    
    fn toggle_overlay(&self) -> ToolResponse {
        // Send IPC message to desktop client
        self.overlay_tx.send(OverlayCommand::Toggle).ok();
        ToolResponse::executed()
    }
}
```

### Agent Intent Recognition

Add to intent definitions:

```typescript
// rio/src/data/intent-definitions.ts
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
    id: "SYS.TOGGLE_OVERLAY",
    patterns: [
      /(hide|show|toggle)\s*(the\s*)?overlay/i,
      /overlay\s*(on|off)/i,
    ],
    slots: [],
    confirmation_prompt: null
  }
];
```

## Confirmation Flow

For actions requiring confirmation:

```
Pilot: "Reset seat position"
AI: "Reset seat position? Say 'confirm' or 'cancel'"
Pilot: "Confirm"
[Executes]
AI: "Seat position reset"
```

State machine:
```
IDLE → PENDING_CONFIRMATION → EXECUTED
                ↓
             CANCELLED
```

## Kill Switch

Global safety mechanism:

```typescript
// Keyboard shortcut: Ctrl+Shift+K
// Voice: "Kill switch on/off"

// When enabled:
// - All SYS.* actions blocked
// - Overlay shows "KILL SWITCH ACTIVE" banner
// - Must be disabled via keyboard or voice
```

## Dependencies

### Windows Key Simulation

```toml
# Cargo.toml
[target.'cfg(windows)'.dependencies]
winapi = { version = "0.3", features = ["winuser"] }
```

## Success Criteria

- [ ] "Reset seat" sends F12 key to active window
- [ ] "Toggle overlay" shows/hides overlay
- [ ] Confirmation required for seat reset
- [ ] Cooldown prevents spam
- [ ] Kill switch blocks all system actions
- [ ] Actions logged with trace IDs
