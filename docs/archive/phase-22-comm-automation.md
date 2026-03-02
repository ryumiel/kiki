> **ARCHIVED**: This document describes the original TCP-based Lua integration approach (port 44100).
> This was superseded by VAICOM PRO UDP integration in January 2026.
> See `src/adapters/vaicom/` for current implementation.
> Preserved for historical context and design rationale.

---

# Phase 22: Comm Menu Automation

> **Status Update (January 2026)**: F-key simulation was superseded by VAICOM direct wMsg commands. Comm intents now route through `src/adapters/vaicom/intents.rs`. The design below is preserved for historical context.

> **Status:** Implemented  
> **Priority:** High  
> **Dependencies:** Phase 21 (DCS Lua Integration)

## Goal

Enable voice-driven execution of DCS comm menu commands, allowing pilots to:

- Request refueling from tankers
- Check in with AWACS/GCI
- Communicate with ATC
- Call the ball on carrier approach
- Coordinate with wingmen

## Background

DCS World has a hierarchical comm menu system accessed via keyboard (default: `\` key). Each menu item sends a specific command that triggers AI responses and game actions.

**Current state:** Jarvis can grade comm phrasing and show overlay cards, but cannot actually execute the comm in DCS.

**Target state:** Voice command → Jarvis validates → DCS comm menu executes → AI responds.

## Design

### Comm Command Structure

DCS comm commands follow a hierarchical pattern:

```
F1-F12 (Recipients)
└── F1-F12 (Categories)
    └── F1-F12 (Specific Messages)
```

**Example:** Tanker refuel request
```
F8 (Other) → F1 (Tanker) → F1 (Request Refuel)
```

### Command Execution Approaches

#### Approach 1: Keyboard Simulation (Simple)

Simulate F-key presses to navigate comm menu:

```lua
function jarvis.sendComm(path)
    -- path = {8, 1, 1} for F8 → F1 → F1
    for _, key in ipairs(path) do
        local keyCode = 0x70 + key - 1  -- F1 = 0x70
        Input.keyDown(keyCode)
        Input.keyUp(keyCode)
        -- Small delay between keys
    end
end
```

**Pros:** Simple, works universally  
**Cons:** Timing-sensitive, may conflict with user input

#### Approach 2: Direct Command API (Preferred)

Use internal DCS command API (from VAICOM analysis):

```lua
function jarvis.sendCommDirect(command, params)
    -- Access the comm panel device
    local commPanel = GetDevice(COMM_PANEL_DEVICE_ID)
    if commPanel then
        commPanel:performClickableAction(command, params)
    end
end
```

**Pros:** Reliable, no timing issues  
**Cons:** Requires research into command IDs per aircraft

#### Approach 3: Radio Command Hook (Advanced)

Hook into `RadioCommandDialogsPanel.lua` like VAICOM:

```lua
-- Intercept and inject commands
local originalSendMessage = data.pComm.sendRawMessage
data.pComm.sendRawMessage = function(self, cmd, params)
    -- Log or modify
    originalSendMessage(self, cmd, params)
end
```

**Pros:** Full control, access to all comm state  
**Cons:** Complex, potential compatibility issues

### Recommended Approach

Start with **Approach 1** (keyboard simulation) for quick wins, then migrate to **Approach 2** as we learn command IDs.

### Protocol Extension

Add new command type to Phase 21 protocol:

```typescript
interface CommSendPayload {
  // Option 1: Key sequence
  key_sequence?: number[];  // [8, 1, 1] for F8-F1-F1
  
  // Option 2: Direct command (future)
  command_id?: string;      // "tanker_request_refuel"
  
  // Common
  recipient?: string;       // "Texaco" (for validation)
  radio?: "uhf" | "vhf";    // Which radio to use
}
```

### F-14B Comm Menu Mapping

| Intent | Key Sequence | Description |
|--------|--------------|-------------|
| `COMMS.TANKER_REQUEST_REFUEL` | F8 → F1 → F1 | Request refueling |
| `COMMS.TANKER_READY_PRECONTACT` | F8 → F1 → F2 | Ready for precontact |
| `COMMS.TANKER_REFUELING_COMPLETE` | F8 → F1 → F4 | Departing tanker |
| `COMMS.AWACS_DECLARE` | F8 → F2 → F1 | Request bogey dope |
| `COMMS.AWACS_PICTURE` | F8 → F2 → F2 | Request picture |
| `COMMS.ATC_INBOUND` | F8 → F3 → F1 | Inbound to airfield |
| `COMMS.ATC_REQUEST_LANDING` | F8 → F3 → F2 | Request landing |
| `COMMS.MARSHAL_CHECKIN` | F8 → F4 → F1 | Check in with carrier |
| `COMMS.BALL_CALL` | F8 → F4 → F4 | Call the ball |
| `COMMS.WINGMAN_ATTACK` | F1 → F1 | Wingman attack my target |
| `COMMS.WINGMAN_COVER` | F1 → F2 | Wingman cover me |

### Pre-Execution Validation

Before executing a comm command, validate:

1. **Radio selected:** Is the correct radio active?
2. **Frequency tuned:** Is the recipient's frequency set?
3. **Recipient available:** Is the recipient in the mission?
4. **Cooldown:** Has enough time passed since last call?

```rust
pub async fn validate_comm_request(
    context: &ContextSnapshot,
    intent: &CommIntent,
) -> Result<(), BlockedReason> {
    // Check radio selection
    if !context.is_radio_selected(intent.required_radio) {
        return Err(BlockedReason::RadioNotSelected);
    }
    
    // Check frequency (if known)
    if let Some(freq) = intent.required_frequency {
        if context.current_frequency != freq {
            return Err(BlockedReason::FreqMismatch);
        }
    }
    
    // Check recipient availability (from Phase 24)
    if !context.is_recipient_available(&intent.recipient) {
        return Err(BlockedReason::RecipientNotAvailable);
    }
    
    // Check cooldown
    if context.is_cooldown_active(&intent.id) {
        return Err(BlockedReason::CooldownActive);
    }
    
    Ok(())
}
```

## Implementation

### Lua Script Updates

```lua
-- Add to JarvisExport.lua

local commMappings = {
    ["COMMS.TANKER_REQUEST_REFUEL"] = {8, 1, 1},
    ["COMMS.TANKER_READY_PRECONTACT"] = {8, 1, 2},
    ["COMMS.AWACS_DECLARE"] = {8, 2, 1},
    ["COMMS.BALL_CALL"] = {8, 4, 4},
    -- ... etc
}

function jarvis.sendCommSequence(intentId)
    local sequence = commMappings[intentId]
    if not sequence then
        return { success = false, error = "Unknown intent: " .. intentId }
    end
    
    for i, key in ipairs(sequence) do
        local keyCode = 0x70 + key - 1  -- F1 = 0x70
        
        -- Schedule key press with delay
        timer.scheduleFunction(function()
            Input.keyDown(keyCode)
            timer.scheduleFunction(function()
                Input.keyUp(keyCode)
            end, nil, timer.getTime() + 0.05)
        end, nil, timer.getTime() + (i - 1) * 0.15)
    end
    
    return { success = true }
end

-- Handle comm_send commands
if cmd.type == "comm_send" then
    if cmd.payload.key_sequence then
        response = jarvis.sendKeySequence(cmd.payload.key_sequence)
    elseif cmd.payload.intent_id then
        response = jarvis.sendCommSequence(cmd.payload.intent_id)
    end
end
```

### Core Module Updates

```rust
// core/src/dcs_lua/commands.rs

impl DcsCommand {
    pub fn comm_send(intent_id: &str) -> Self {
        DcsCommand::CommSend {
            id: Uuid::new_v4().to_string(),
            payload: CommSendPayload {
                intent_id: Some(intent_id.to_string()),
                key_sequence: None,
                recipient: None,
            },
        }
    }
    
    pub fn comm_send_keys(sequence: Vec<u8>) -> Self {
        DcsCommand::CommSend {
            id: Uuid::new_v4().to_string(),
            payload: CommSendPayload {
                intent_id: None,
                key_sequence: Some(sequence),
                recipient: None,
            },
        }
    }
}
```

### Agent Integration

```typescript
// agent-service/src/agent/comm-executor.ts

export class CommExecutor {
    constructor(private coreClient: CoreClient) {}
    
    async executeComm(intent: CommIntent, context: ContextSnapshot): Promise<CommResult> {
        // Validate first
        const validation = this.validateComm(intent, context);
        if (!validation.valid) {
            return {
                status: "blocked",
                reason: validation.reason,
                suggestion: validation.suggestion,
            };
        }
        
        // Send to core for DCS execution
        const response = await this.coreClient.sendToolRequest({
            tool_id: "dcs.comm.execute",
            args: {
                intent_id: intent.id,
            },
        });
        
        return {
            status: response.success ? "executed" : "failed",
            error: response.error,
        };
    }
}
```

## File Changes

| File | Action |
|------|--------|
| `scripts/dcs/JarvisExport.lua` | Update (add comm handling) |
| `core/src/dcs_lua/commands.rs` | Update (add CommSend command) |
| Legacy Agent comm executor path | Historical (removed; superseded by capability-driven dispatch in `agent-service/src/agent/coordinator.ts`) |
| Legacy comm mappings schema | Historical (removed; metadata consolidated into `intent_definitions/*.json`) |

## Testing

### Unit Tests

- Validate comm intent → key sequence mapping
- Test pre-execution validation logic
- Test cooldown enforcement

### Integration Tests

1. Send comm command → Verify key sequence executed
2. Send to unavailable recipient → Verify blocked with reason
3. Rapid fire commands → Verify cooldown works

### Manual Testing

1. Start DCS with F-14B on tanker mission
2. Voice: "Texaco, Sniper 3, approaching for refuel"
3. Verify:
   - Jarvis validates request
   - DCS comm menu activates
   - Tanker AI responds
   - Response appears in overlay (Phase 25)

## Success Criteria

- [ ] All 12 MVP comm intents can be executed via voice
- [ ] Pre-execution validation prevents invalid commands
- [ ] Overlay shows execution status (success/blocked)
- [ ] Cooldowns prevent comm spam
- [ ] Works reliably without timing issues

## Risks

| Risk | Mitigation |
|------|------------|
| Key timing issues | Start with conservative delays, tune based on testing |
| Menu state confusion | Query menu state before sending, or use direct commands |
| Different comm menus per aircraft | Start with F-14B, abstract for future aircraft |
| Multiplayer restrictions | Document limitations, test on multiplayer servers |

## Future Enhancements

- **Direct command API:** Research DCS internals for more reliable execution
- **Dynamic menu discovery:** Query available comm options from DCS
- **Custom responses:** Hook AI responses for better feedback (Phase 25)
- **Multi-aircraft support:** Abstract comm mappings per aircraft type
