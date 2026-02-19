> **ARCHIVED**: This document describes the original TCP-based Lua integration approach (port 44100).
> This was superseded by VAICOM PRO UDP integration in January 2026.
> See `src/adapters/vaicom/` for current implementation.
> Preserved for historical context and design rationale.

---

# Phase 24: Mission Context

> **Status Update (January 2026)**: State queries implemented via VAICOM port 33492. See `src/adapters/vaicom/state.rs`. The design below is preserved for historical context.

> **Status:** Implemented  
> **Priority:** Medium  
> **Dependencies:** Phase 21 (DCS Lua Integration)

## Goal

Provide dynamic awareness of the mission environment, enabling:

- Automatic discovery of available comm recipients (tankers, AWACS, ATC)
- Knowledge of radio frequencies and channels
- Carrier information (callsign, BRC, recovery case)
- Smart slot population for voice commands

## Background

Currently, Jarvis has limited mission awareness:
- Tanker/carrier callsigns are manually configured or inferred
- Radio frequencies are not validated
- Recipient availability is unknown

**Target state:** Jarvis knows what's in the mission and can intelligently validate commands.

## Design

### Mission Data to Extract

| Category | Data | Source |
|----------|------|--------|
| **Recipients** | Tanker callsigns | `coalition.getServiceProviders()` |
| | AWACS callsigns | `coalition.getServiceProviders()` |
| | ATC (airfields) | `coalition.getServiceProviders()` |
| | Carrier info | Unit search + `getCallsign()` |
| **Frequencies** | UHF presets | Cockpit device query |
| | VHF presets | Cockpit device query |
| | Current freq | `getFrequenciesModulations()` |
| **Navigation** | Waypoints | Mission data |
| | TACAN channels | Beacon search |
| **Environment** | Weather | `getWeather()` |
| | Time of day | `getModelTime()` |

### DCS Scripting APIs

```lua
-- Service provider discovery
local side = coalition.side.BLUE
local tankers = coalition.getServiceProviders(side, coalition.service.TANKER)
local awacs = coalition.getServiceProviders(side, coalition.service.AWACS)
local atc = coalition.getServiceProviders(side, coalition.service.ATC)
local fac = coalition.getServiceProviders(side, coalition.service.FAC)

-- For each service provider
for _, provider in ipairs(tankers) do
    local unit = provider.unit
    local callsign = unit:getCallsign()
    local freq = provider.frequency  -- Hz
    local modulation = provider.modulation  -- 0=AM, 1=FM
end

-- Carrier search (by type)
for _, group in pairs(coalition.getGroups(side)) do
    for _, unit in pairs(group:getUnits()) do
        local typeName = unit:getTypeName()
        if typeName:find("CVN") or typeName:find("Carrier") then
            local callsign = unit:getCallsign()
            local position = unit:getPosition()
            -- Calculate BRC from heading
        end
    end
end

-- Player radio state
local player = world.getPlayer()
if player then
    local comm = player:getCommunicator()
    local freqs = comm:getFrequenciesModulations()
    -- Returns table of {frequency, modulation} pairs
end

-- Mission info
local mission = DCS.getCurrentMission()
local missionName = DCS.getMissionName()
local theatre = mission.theatre
```

### Protocol Extension

```typescript
// State query command
interface QueryStatePayload {
    query_type: "service_providers" | "radio_state" | "carrier_info" | "mission_info";
}

// Service providers response
interface ServiceProvidersData {
    tankers: ServiceProvider[];
    awacs: ServiceProvider[];
    atc: ServiceProvider[];
    fac: ServiceProvider[];
}

interface ServiceProvider {
    callsign: string;
    frequency_hz: number;
    modulation: "AM" | "FM";
    unit_id: number;
    position?: { x: number, y: number, z: number };
}

// Carrier info response
interface CarrierInfoData {
    callsign: string;
    unit_id: number;
    position: { x: number, y: number, z: number };
    heading: number;  // BRC
    tacan_channel?: string;
    icls_channel?: number;
}

// Radio state response
interface RadioStateData {
    uhf: {
        frequency_hz: number;
        preset: number;
        modulation: "AM" | "FM";
    };
    vhf: {
        frequency_hz: number;
        preset: number;
        modulation: "AM" | "FM";
    };
    current_radio: "uhf" | "vhf";
}
```

## Implementation

### Lua Script Updates

```lua
-- Add to JarvisExport.lua

function jarvis.queryServiceProviders()
    local side = coalition.side.BLUE  -- TODO: detect player side
    local result = {
        tankers = {},
        awacs = {},
        atc = {},
        fac = {}
    }
    
    -- Tankers
    local tankers = coalition.getServiceProviders(side, coalition.service.TANKER) or {}
    for _, provider in ipairs(tankers) do
        table.insert(result.tankers, {
            callsign = provider.unit:getCallsign(),
            frequency_hz = provider.frequency,
            modulation = provider.modulation == 0 and "AM" or "FM",
            unit_id = provider.unit:getID()
        })
    end
    
    -- AWACS
    local awacs = coalition.getServiceProviders(side, coalition.service.AWACS) or {}
    for _, provider in ipairs(awacs) do
        table.insert(result.awacs, {
            callsign = provider.unit:getCallsign(),
            frequency_hz = provider.frequency,
            modulation = provider.modulation == 0 and "AM" or "FM",
            unit_id = provider.unit:getID()
        })
    end
    
    -- ATC
    local atc = coalition.getServiceProviders(side, coalition.service.ATC) or {}
    for _, provider in ipairs(atc) do
        table.insert(result.atc, {
            callsign = provider.unit:getCallsign(),
            frequency_hz = provider.frequency,
            modulation = provider.modulation == 0 and "AM" or "FM",
            unit_id = provider.unit:getID()
        })
    end
    
    return result
end

function jarvis.queryCarrierInfo()
    local side = coalition.side.BLUE
    local carriers = {}
    
    for _, group in pairs(coalition.getGroups(side, Group.Category.SHIP) or {}) do
        for _, unit in pairs(group:getUnits() or {}) do
            local typeName = unit:getTypeName()
            if typeName:find("CVN") or typeName:find("Stennis") or typeName:find("Forrestal") then
                local pos = unit:getPosition()
                local heading = math.deg(math.atan2(pos.x.z, pos.x.x))
                if heading < 0 then heading = heading + 360 end
                
                table.insert(carriers, {
                    callsign = unit:getCallsign(),
                    unit_id = unit:getID(),
                    position = unit:getPoint(),
                    heading = heading,
                    type = typeName
                })
            end
        end
    end
    
    return carriers
end

function jarvis.queryRadioState()
    local player = world.getPlayer()
    if not player then
        return { error = "No player unit" }
    end
    
    local comm = player:getCommunicator()
    if not comm then
        return { error = "No communicator" }
    end
    
    local freqs = comm:getFrequenciesModulations()
    -- Parse and return radio state
    return {
        frequencies = freqs
    }
end

-- Handle query_state commands
if cmd.type == "query_state" then
    if cmd.payload.query_type == "service_providers" then
        response.data = jarvis.queryServiceProviders()
        response.success = true
    elseif cmd.payload.query_type == "carrier_info" then
        response.data = jarvis.queryCarrierInfo()
        response.success = true
    elseif cmd.payload.query_type == "radio_state" then
        response.data = jarvis.queryRadioState()
        response.success = true
    elseif cmd.payload.query_type == "mission_info" then
        response.data = {
            mission_name = DCS.getMissionName(),
            theatre = DCS.getCurrentMission().theatre,
            time = timer.getTime()
        }
        response.success = true
    end
end
```

### Core Module

```rust
// core/src/mission/mod.rs

pub struct MissionContext {
    pub tankers: Vec<ServiceProvider>,
    pub awacs: Vec<ServiceProvider>,
    pub atc: Vec<ServiceProvider>,
    pub carriers: Vec<CarrierInfo>,
    pub last_updated: Instant,
}

impl MissionContext {
    pub async fn refresh(&mut self, lua_client: &DcsLuaClient) -> Result<(), Error> {
        // Query service providers
        let providers = lua_client.query_service_providers().await?;
        self.tankers = providers.tankers;
        self.awacs = providers.awacs;
        self.atc = providers.atc;
        
        // Query carrier info
        self.carriers = lua_client.query_carrier_info().await?;
        
        self.last_updated = Instant::now();
        Ok(())
    }
    
    pub fn find_recipient(&self, callsign: &str) -> Option<&ServiceProvider> {
        // Search all categories
        self.tankers.iter()
            .chain(self.awacs.iter())
            .chain(self.atc.iter())
            .find(|p| p.callsign.eq_ignore_ascii_case(callsign))
    }
    
    pub fn is_recipient_available(&self, recipient: &str) -> bool {
        self.find_recipient(recipient).is_some()
    }
    
    pub fn get_recipient_frequency(&self, recipient: &str) -> Option<u64> {
        self.find_recipient(recipient).map(|p| p.frequency_hz)
    }
}
```

### Enhanced Validation

```rust
// Update comm validation to use mission context

pub async fn validate_comm_request(
    context: &ContextSnapshot,
    mission: &MissionContext,
    intent: &CommIntent,
) -> Result<(), BlockedReason> {
    // NEW: Check recipient availability from mission context
    if let Some(recipient) = &intent.recipient {
        if !mission.is_recipient_available(recipient) {
            return Err(BlockedReason::RecipientNotAvailable {
                recipient: recipient.clone(),
                available: mission.list_available_callsigns(),
            });
        }
        
        // NEW: Check frequency match
        if let Some(required_freq) = mission.get_recipient_frequency(recipient) {
            if context.current_frequency != required_freq {
                return Err(BlockedReason::FreqMismatch {
                    current: context.current_frequency,
                    required: required_freq,
                    recipient: recipient.clone(),
                });
            }
        }
    }
    
    // Existing checks...
    Ok(())
}
```

### Automatic Slot Population

When user says "Request refuel", automatically fill in the tanker:

```typescript
// agent-service/src/agent/slot-resolver.ts

export class SlotResolver {
    constructor(private missionContext: MissionContext) {}
    
    resolveSlots(intent: CommIntent, transcript: string): ResolvedSlots {
        const slots: ResolvedSlots = {};
        
        // If recipient not specified, infer from mission
        if (intent.requires.includes("recipient") && !this.hasRecipient(transcript)) {
            if (intent.category === "tanker") {
                // Use first available tanker
                const tanker = this.missionContext.tankers[0];
                if (tanker) {
                    slots.recipient = tanker.callsign;
                    slots.frequency = tanker.frequency_hz;
                    slots.inferred = true;
                }
            }
        }
        
        return slots;
    }
}
```

## Mission Scan Timing

Query mission context at strategic points:

1. **On mission load** - Full scan
2. **On connection** - Full scan
3. **Periodically** - Every 60 seconds (recipients may change)
4. **Before comm execution** - Validate recipient still exists

```rust
impl CoreRuntime {
    async fn on_mission_loaded(&mut self) {
        log::info!("Mission loaded, scanning context...");
        self.mission_context.refresh(&self.lua_client).await.ok();
        
        // Log available recipients
        for tanker in &self.mission_context.tankers {
            log::info!("Tanker available: {} @ {} MHz", 
                tanker.callsign, tanker.frequency_hz / 1_000_000);
        }
    }
}
```

## File Changes

| File | Action |
|------|--------|
| `scripts/dcs/JarvisExport.lua` | Update (add query functions) |
| `core/src/mission/mod.rs` | Create |
| `core/src/mission/context.rs` | Create |
| `core/src/mission/providers.rs` | Create |
| `agent-service/src/agent/slot-resolver.ts` | Create |

## Testing

### Unit Tests

- Service provider parsing
- Carrier info extraction
- Recipient lookup
- Frequency validation

### Integration Tests

1. Load mission with tanker → Verify tanker discovered
2. Query radio state → Verify frequencies returned
3. Comm to unavailable recipient → Verify blocked with helpful message

### Manual Testing

1. Load mission with multiple tankers
2. Say "Request refuel" without specifying tanker
3. Verify Jarvis picks correct tanker or asks for clarification
4. Verify frequency validation works

## Success Criteria

- [ ] All service providers discovered on mission load
- [ ] Carrier information extracted (callsign, BRC)
- [ ] Radio frequencies validated before comm execution
- [ ] Automatic slot population for unambiguous cases
- [ ] Clear error messages when recipient unavailable

## UX Improvements

### Smart Suggestions

When recipient is ambiguous:

```
"Multiple tankers available: Texaco and Shell. Which would you like?"
```

### Frequency Hints

When frequency is wrong:

```
"Blocked: Tune to 265.0 MHz to contact Texaco"
```

### Carrier Context

Provide carrier-specific info:

```
"Carrier Lincoln on BRC 340, Case I recovery in progress"
```

## Risks

| Risk | Mitigation |
|------|------------|
| Service provider API changes | Wrap in try/catch, graceful degradation |
| Player coalition detection | Query from player unit, not hardcode |
| Carrier detection accuracy | Test with multiple carrier types |
| Query performance | Cache results, don't query every frame |

## Future Enhancements

- **Weather awareness:** Adjust comm phraseology for conditions
- **Traffic awareness:** Know other aircraft in pattern
- **Dynamic updates:** Track recipient position changes
- **Mission briefing:** Parse mission briefing text if accessible
