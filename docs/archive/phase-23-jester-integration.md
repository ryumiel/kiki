> **ARCHIVED**: This document describes the original TCP-based Lua integration approach (port 44100).
> This was superseded by VAICOM PRO UDP integration in January 2026.
> See `src/adapters/vaicom/` for current implementation.
> Preserved for historical context and design rationale.

---

# Phase 23: Jester Integration

> **Status Update (January 2026)**: Implemented via VAICOM AIRIO device control. See `src/adapters/vaicom/jester/`. The design below is preserved for historical context.

> **Status:** Implemented  
> **Priority:** High  
> **Dependencies:** Phase 21 (DCS Lua Integration)

## Goal

Provide full voice control of Jester, the AI RIO (Radar Intercept Officer) in the F-14B Tomcat, enabling pilots to:

- Control radar modes and target locks
- Select and configure weapons
- Tune TACAN and navigation systems
- Manage datalink and countermeasures
- Issue crew commands

## Background

Jester is Heatblur's AI RIO for the F-14 Tomcat in DCS World. The pilot interacts with Jester through a radial "wheel menu" accessible via keybind. Each menu option sends a command to Jester to perform RIO duties.

**Reference:** VAICOM AIRIO module source is available at `third_party/VAICOM-Community/` for analyzing Device 62 Jester commands.

## Design

### Jester Wheel Architecture

Jester is controlled through **Device 62** with specific command IDs:

| Action | Device | Command | Value |
|--------|--------|---------|-------|
| Open wheel | 62 | 3550 | 1 |
| Close wheel | 62 | 3725 | 1 |
| Select option 1 | 62 | 3551 | -1 |
| Select option 2 | 62 | 3552 | -1 |
| ... | ... | ... | ... |
| Select option 8 | 62 | 3558 | -1 |

### Wheel Menu Structure

The Jester wheel has multiple levels of nested menus:

```
Root Menu
├── [1] Radar
│   ├── [1] TWS Auto
│   ├── [2] RWS
│   ├── [3] Pulse STT
│   ├── [4] PD STT
│   └── [5] Spotlight
├── [2] Weapons
│   ├── [1] Phoenix
│   ├── [2] Sparrow
│   ├── [3] Sidewinder
│   └── [4] Gun
├── [3] Navigation
│   ├── [1] TACAN
│   ├── [2] Waypoints
│   └── [3] INS
├── [4] Datalink
│   ├── [1] Link-4A On
│   ├── [2] Link-4A Off
│   └── [3] DL Target
├── [5] Countermeasures
│   ├── [1] Chaff
│   ├── [2] Flare
│   └── [3] ECM
├── [6] Crew
│   ├── [1] Eject Warning
│   └── [2] Seat Adjust
├── [7] Radio/ICS
└── [8] Context Menu (varies)
```

### Command Sequence Pattern

To execute a Jester command:

1. Open the wheel (Device 62, Command 3550, Value 1)
2. Wait for wheel animation (~100ms)
3. Select option N (Device 62, Command 3550+N, Value -1)
4. Repeat for nested menus
5. Wheel auto-closes after selection

**Example:** Select "TWS Auto" radar mode

```lua
-- Open wheel
GetDevice(62):performClickableAction(3550, 1)
-- Wait
timer.scheduleFunction(function()
    -- Select Radar (option 1)
    GetDevice(62):performClickableAction(3551, -1)
end, nil, timer.getTime() + 0.1)
-- Wait for submenu
timer.scheduleFunction(function()
    -- Select TWS Auto (option 1)
    GetDevice(62):performClickableAction(3551, -1)
end, nil, timer.getTime() + 0.2)
```

### Voice Command Mapping

| Voice Command | Jester Action | Sequence |
|---------------|---------------|----------|
| "Jester, TWS Auto" | Radar → TWS Auto | [1, 1] |
| "Jester, RWS" | Radar → RWS | [1, 2] |
| "Jester, lock target" | Radar → Spotlight/STT | [1, 5] |
| "Jester, select Phoenix" | Weapons → Phoenix | [2, 1] |
| "Jester, select Sparrow" | Weapons → Sparrow | [2, 2] |
| "Jester, select Sidewinder" | Weapons → Sidewinder | [2, 3] |
| "Jester, tune TACAN" | Navigation → TACAN | [3, 1] |
| "Jester, waypoint next" | Navigation → Waypoints | [3, 2] |
| "Jester, datalink on" | Datalink → Link-4A On | [4, 1] |
| "Jester, chaff" | Countermeasures → Chaff | [5, 1] |
| "Jester, flare" | Countermeasures → Flare | [5, 2] |

### Intent Definitions

Add new Jester intents to the intent catalog:

```typescript
// Jester intent definitions
const jesterIntents: IntentDefinition[] = [
    // Radar
    {
        id: "JESTER.RADAR_TWS_AUTO",
        category: "jester",
        triggers: ["tws auto", "track while scan", "tws"],
        sequence: [1, 1],
        description: "Set radar to TWS Auto mode"
    },
    {
        id: "JESTER.RADAR_RWS",
        category: "jester",
        triggers: ["rws", "range while scan"],
        sequence: [1, 2],
        description: "Set radar to RWS mode"
    },
    {
        id: "JESTER.RADAR_STT",
        category: "jester",
        triggers: ["lock target", "stt", "single target track", "spotlight"],
        sequence: [1, 5],
        description: "Lock target in STT mode"
    },
    
    // Weapons
    {
        id: "JESTER.WEAPON_PHOENIX",
        category: "jester",
        triggers: ["phoenix", "select phoenix", "aim-54"],
        sequence: [2, 1],
        description: "Select AIM-54 Phoenix missile"
    },
    {
        id: "JESTER.WEAPON_SPARROW",
        category: "jester",
        triggers: ["sparrow", "select sparrow", "aim-7"],
        sequence: [2, 2],
        description: "Select AIM-7 Sparrow missile"
    },
    {
        id: "JESTER.WEAPON_SIDEWINDER",
        category: "jester",
        triggers: ["sidewinder", "select sidewinder", "aim-9", "fox 2"],
        sequence: [2, 3],
        description: "Select AIM-9 Sidewinder missile"
    },
    
    // Navigation
    {
        id: "JESTER.NAV_TACAN",
        category: "jester",
        triggers: ["tune tacan", "tacan", "set tacan"],
        sequence: [3, 1],
        slots: ["tacan_channel"],
        description: "Tune TACAN to specified channel"
    },
    
    // Datalink
    {
        id: "JESTER.DATALINK_ON",
        category: "jester",
        triggers: ["datalink on", "link on", "link 4 on"],
        sequence: [4, 1],
        description: "Enable Link-4A datalink"
    },
    {
        id: "JESTER.DATALINK_OFF",
        category: "jester",
        triggers: ["datalink off", "link off", "link 4 off"],
        sequence: [4, 2],
        description: "Disable Link-4A datalink"
    },
    
    // Countermeasures
    {
        id: "JESTER.CM_CHAFF",
        category: "jester",
        triggers: ["chaff", "dispense chaff"],
        sequence: [5, 1],
        description: "Dispense chaff"
    },
    {
        id: "JESTER.CM_FLARE",
        category: "jester",
        triggers: ["flare", "dispense flare"],
        sequence: [5, 2],
        description: "Dispense flares"
    },
];
```

## Implementation

### Lua Script Updates

```lua
-- Add to JarvisExport.lua

local JESTER_DEVICE = 62
local JESTER_WHEEL_OPEN = 3550
local JESTER_WHEEL_CLOSE = 3725

-- Execute Jester command sequence
function jarvis.jesterCommand(sequence)
    local device = GetDevice(JESTER_DEVICE)
    if not device then
        return { success = false, error = "Jester device not available" }
    end
    
    -- Open wheel
    device:performClickableAction(JESTER_WHEEL_OPEN, 1)
    
    -- Execute each selection in sequence
    local delay = 0.1
    for i, option in ipairs(sequence) do
        timer.scheduleFunction(function()
            device:performClickableAction(JESTER_WHEEL_OPEN + option, -1)
        end, nil, timer.getTime() + delay * i)
    end
    
    return { success = true }
end

-- Handle jester_command in processCommand
if cmd.type == "jester_command" then
    response = jarvis.jesterCommand(cmd.payload.sequence)
    response.id = cmd.id
end
```

### Protocol Extension

```typescript
// Add to protocol types

interface JesterCommandPayload {
    sequence: number[];      // Menu option sequence [1, 3, 2]
    intent_id?: string;      // Optional intent ID for logging
    slots?: {
        tacan_channel?: string;
        waypoint?: number;
    };
}

// Command type
interface DcsCommand {
    type: "device_action" | "comm_send" | "jester_command" | "query_state";
    // ...
}
```

### Core Module

```rust
// core/src/jester/mod.rs

pub mod commands;
pub mod intents;

use crate::dcs_lua::{DcsCommand, DcsLuaClient};

pub struct JesterController {
    lua_client: DcsLuaClient,
}

impl JesterController {
    pub async fn execute(&self, intent_id: &str) -> Result<(), JesterError> {
        let intent = self.get_intent(intent_id)?;
        
        let command = DcsCommand::JesterCommand {
            id: Uuid::new_v4().to_string(),
            payload: JesterCommandPayload {
                sequence: intent.sequence.clone(),
                intent_id: Some(intent_id.to_string()),
            },
        };
        
        let response = self.lua_client.send(command).await?;
        
        if response.success {
            Ok(())
        } else {
            Err(JesterError::ExecutionFailed(response.error.unwrap_or_default()))
        }
    }
}
```

### Agent Integration

```typescript
// agent-service/src/agent/jester-handler.ts

export class JesterHandler {
    private jesterIntents: Map<string, JesterIntent>;
    
    constructor(private coreClient: CoreClient) {
        this.loadIntents();
    }
    
    async handleJesterCommand(transcript: string): Promise<JesterResult> {
        // Match transcript to Jester intent
        const intent = this.matchIntent(transcript);
        if (!intent) {
            return { status: "no_match" };
        }
        
        // Extract slots if needed (e.g., TACAN channel)
        const slots = this.extractSlots(transcript, intent);
        
        // Send to core
        const response = await this.coreClient.sendToolRequest({
            tool_id: "jester.execute",
            args: {
                intent_id: intent.id,
                slots,
            },
        });
        
        // Provide voice feedback
        return {
            status: response.success ? "executed" : "failed",
            feedback: intent.voiceFeedback || `Jester: ${intent.description}`,
        };
    }
    
    private matchIntent(transcript: string): JesterIntent | null {
        const normalized = transcript.toLowerCase();
        
        // Check if it's a Jester command
        if (!normalized.includes("jester")) {
            return null;
        }
        
        // Match triggers
        for (const intent of this.jesterIntents.values()) {
            for (const trigger of intent.triggers) {
                if (normalized.includes(trigger)) {
                    return intent;
                }
            }
        }
        
        return null;
    }
}
```

## File Changes

| File | Action |
|------|--------|
| `scripts/dcs/JarvisExport.lua` | Update (add Jester handling) |
| `core/src/jester/mod.rs` | Create |
| `core/src/jester/commands.rs` | Create |
| `core/src/jester/intents.rs` | Create |
| `agent-service/src/agent/jester-handler.ts` | Create |
| `shared/schemas/jester-intents.json` | Create |
| `agent-service/src/data/jester-definitions.ts` | Create |

## State Tracking

Track Jester state to provide context-aware commands:

```rust
pub struct JesterState {
    pub radar_mode: RadarMode,
    pub selected_weapon: WeaponType,
    pub tacan_channel: Option<String>,
    pub datalink_active: bool,
    pub current_menu: Option<MenuPath>,
}

pub enum RadarMode {
    Off,
    TwsAuto,
    Rws,
    PulseSTT,
    PdSTT,
    Spotlight,
}

pub enum WeaponType {
    None,
    Phoenix,
    Sparrow,
    Sidewinder,
    Gun,
}
```

## Voice Feedback

Provide audio confirmation of Jester actions:

```typescript
const voiceFeedbacks: Record<string, string> = {
    "JESTER.RADAR_TWS_AUTO": "Jester: Switching to TWS Auto",
    "JESTER.RADAR_RWS": "Jester: RWS selected",
    "JESTER.WEAPON_PHOENIX": "Jester: Phoenix selected",
    "JESTER.WEAPON_SPARROW": "Jester: Sparrow ready",
    "JESTER.WEAPON_SIDEWINDER": "Jester: Heaters selected",
    "JESTER.DATALINK_ON": "Jester: Datalink active",
    "JESTER.CM_CHAFF": "Jester: Chaff away",
    "JESTER.CM_FLARE": "Jester: Flares away",
};
```

## Testing

### Unit Tests

- Intent matching from transcripts
- Sequence generation for each intent
- Slot extraction (TACAN channel, waypoint)

### Integration Tests

1. "Jester, TWS Auto" → Verify Device 62 commands sent
2. "Jester, select Phoenix" → Verify weapon selection sequence
3. "Jester, tune TACAN 72X" → Verify TACAN with slot extraction

### Manual Testing

1. Start DCS with F-14B
2. Test each Jester voice command category
3. Verify:
   - Wheel opens correctly
   - Correct option selected
   - Jester executes action
   - Voice feedback plays

## Success Criteria

- [ ] All major Jester wheel options controllable by voice
- [ ] Reliable command execution (>95% success rate)
- [ ] Voice feedback for all actions
- [ ] State tracking for context-aware commands
- [ ] TACAN channel slot extraction working

## Full Command Reference

### Radar Commands

| Voice | Intent | Sequence | Notes |
|-------|--------|----------|-------|
| "TWS Auto" | JESTER.RADAR_TWS_AUTO | [1, 1] | Primary A2A mode |
| "RWS" | JESTER.RADAR_RWS | [1, 2] | Range While Scan |
| "Pulse STT" | JESTER.RADAR_PULSE_STT | [1, 3] | Close range lock |
| "PD STT" | JESTER.RADAR_PD_STT | [1, 4] | Pulse Doppler lock |
| "Spotlight" | JESTER.RADAR_SPOTLIGHT | [1, 5] | Quick lock |

### Weapon Commands

| Voice | Intent | Sequence | Notes |
|-------|--------|----------|-------|
| "Phoenix" | JESTER.WEAPON_PHOENIX | [2, 1] | AIM-54 |
| "Sparrow" | JESTER.WEAPON_SPARROW | [2, 2] | AIM-7 |
| "Sidewinder" | JESTER.WEAPON_SIDEWINDER | [2, 3] | AIM-9 |
| "Guns" | JESTER.WEAPON_GUN | [2, 4] | M61 Vulcan |

### Navigation Commands

| Voice | Intent | Sequence | Notes |
|-------|--------|----------|-------|
| "TACAN [channel]" | JESTER.NAV_TACAN | [3, 1] | Requires channel slot |
| "Next waypoint" | JESTER.NAV_WPT_NEXT | [3, 2, 1] | |
| "Previous waypoint" | JESTER.NAV_WPT_PREV | [3, 2, 2] | |

### Datalink Commands

| Voice | Intent | Sequence | Notes |
|-------|--------|----------|-------|
| "Datalink on" | JESTER.DATALINK_ON | [4, 1] | Link-4A |
| "Datalink off" | JESTER.DATALINK_OFF | [4, 2] | |

### Countermeasures

| Voice | Intent | Sequence | Notes |
|-------|--------|----------|-------|
| "Chaff" | JESTER.CM_CHAFF | [5, 1] | |
| "Flare" | JESTER.CM_FLARE | [5, 2] | |

## Risks

| Risk | Mitigation |
|------|------------|
| Wheel timing issues | Tune delays based on testing; add retry logic |
| Menu state desync | Track menu state; reset on errors |
| Different Jester versions | Document supported Heatblur versions |
| Conflicting keybinds | Detect and warn about conflicts |

## Future Enhancements

- **Natural language:** "Jester, lock that bandit at 2 o'clock"
- **Contextual commands:** Auto-select weapon based on target type
- **Multi-step sequences:** "Jester, set up for Phoenix shot" (multiple actions)
- **RIO personality:** Different acknowledgment styles
