> **ARCHIVED**: This document describes the original TCP-based Lua integration approach (port 44100).
> This was superseded for comm/Jester command execution by VAICOM PRO UDP integration in January 2026.
> See `src/adapters/vaicom/` for current implementation.
> Note: The runtime may still use TCP `44100` as an optional telemetry/events feed (Core connects as a client); see `src/adapters/dcs_lua/`.
> Preserved for historical context and design rationale.

---

# Phase 21: DCS Lua Integration

> **Status Update (January 2026)**: This custom TCP command/control approach was superseded by VAICOM PRO UDP integration. See `src/adapters/vaicom/` for current implementation. The design below is preserved for historical context.

> **Status:** Implemented  
> **Priority:** Critical (foundation for all post-MVP features)  
> **Dependencies:** None

## Goal

Establish bidirectional communication between Jarvis Core and DCS World via a custom Export.lua script, enabling:

- Sending commands to DCS (comm menus, cockpit controls, Jester)
- Receiving state updates beyond DCS-BIOS
- Health monitoring and connection management

## Background

Currently, Jarvis receives telemetry via DCS-BIOS (UDP multicast, read-only). To control DCS, we need to inject commands through Lua scripting.

**Reference:** VAICOM Community source is available at `third_party/VAICOM-Community/` for analyzing LuaSocket bidirectional communication patterns.

## Design

### Transport

| Aspect | Decision |
|--------|----------|
| Protocol | TCP (single socket, bidirectional) |
| Port | `44100` (configurable) |
| Format | JSON messages with newline delimiter |
| Location | `Scripts/Hooks/JarvisExport.lua` |

**Why TCP over UDP:**
- Guaranteed delivery for commands
- Simpler than VAICOM's multi-port UDP setup
- No compatibility requirement with VAICOM

### Message Protocol

```typescript
// Core → DCS (Command)
interface DcsCommand {
  id: string;           // Unique command ID for correlation
  type: "device_action" | "comm_send" | "query_state";
  payload: object;
}

// DCS → Core (Response)
interface DcsResponse {
  id: string;           // Correlates to command ID
  success: boolean;
  error?: string;
  data?: object;
}

// DCS → Core (Event)
interface DcsEvent {
  type: "state_update" | "message" | "mission_change";
  payload: object;
}
```

### Example Messages

```json
// Command: Perform cockpit action
{
  "id": "cmd_001",
  "type": "device_action",
  "payload": {
    "device": 62,
    "command": 3550,
    "value": 1
  }
}

// Response: Success
{
  "id": "cmd_001",
  "success": true
}

// Event: Mission loaded
{
  "type": "mission_change",
  "payload": {
    "mission_name": "Persian Gulf Training",
    "player_slot": "F-14B_1"
  }
}
```

## Implementation

### Lua Script (`scripts/dcs/JarvisExport.lua`)

```lua
-- Jarvis DCS Integration Script
-- Install to: Saved Games\DCS\Scripts\Hooks\

local socket = require("socket")
local JSON = require("JSON")  -- Or use dkjson

local jarvis = {
    host = "127.0.0.1",
    port = 44100,
    client = nil,
    buffer = "",
    connected = false,
    reconnect_interval = 5,
    last_reconnect = 0
}

-- Connection management
function jarvis.connect()
    jarvis.client = socket.tcp()
    jarvis.client:settimeout(0)  -- Non-blocking
    local result, err = jarvis.client:connect(jarvis.host, jarvis.port)
    if result or err == "timeout" then
        jarvis.connected = true
        jarvis.send({ type = "hello", version = "1.0" })
        log.write("JARVIS", log.INFO, "Connected to Jarvis Core")
    else
        jarvis.connected = false
        log.write("JARVIS", log.WARNING, "Connection failed: " .. tostring(err))
    end
end

-- Send JSON message
function jarvis.send(msg)
    if jarvis.connected and jarvis.client then
        local json = JSON:encode(msg) .. "\n"
        jarvis.client:send(json)
    end
end

-- Process incoming commands
function jarvis.processCommand(cmd)
    local response = { id = cmd.id, success = false }
    
    if cmd.type == "device_action" then
        local device = GetDevice(cmd.payload.device)
        if device then
            device:performClickableAction(cmd.payload.command, cmd.payload.value)
            response.success = true
        else
            response.error = "Device not found: " .. tostring(cmd.payload.device)
        end
        
    elseif cmd.type == "query_state" then
        -- Handle state queries (Phase 24)
        response.success = true
        response.data = {}
        
    else
        response.error = "Unknown command type: " .. tostring(cmd.type)
    end
    
    jarvis.send(response)
end

-- Frame callback (runs every frame)
function jarvis.onFrame()
    if not jarvis.connected then
        local now = socket.gettime()
        if now - jarvis.last_reconnect > jarvis.reconnect_interval then
            jarvis.last_reconnect = now
            jarvis.connect()
        end
        return
    end
    
    -- Read incoming data
    local data, err = jarvis.client:receive("*l")
    if data then
        local ok, cmd = pcall(JSON.decode, JSON, data)
        if ok and cmd then
            jarvis.processCommand(cmd)
        end
    elseif err == "closed" then
        jarvis.connected = false
        log.write("JARVIS", log.WARNING, "Connection closed")
    end
end

-- DCS callbacks
local callbacks = {}

callbacks.onSimulationFrame = function()
    jarvis.onFrame()
end

callbacks.onMissionLoadEnd = function()
    jarvis.send({
        type = "mission_change",
        payload = {
            mission_name = DCS.getMissionName(),
            theatre = DCS.getCurrentMission().theatre
        }
    })
end

DCS.setUserCallbacks(callbacks)

-- Initial connection attempt
jarvis.connect()
```

### Rust Core Module (`core/src/dcs_lua/`)

```
core/src/dcs_lua/
├── mod.rs           # Module root
├── server.rs        # TCP server (async)
├── protocol.rs      # Message types and (de)serialization
└── commands.rs      # Command builders
```

**Module structure:**

```rust
// mod.rs
pub mod server;
pub mod protocol;
pub mod commands;

pub use server::DcsLuaServer;
pub use protocol::{DcsCommand, DcsResponse, DcsEvent};
```

```rust
// protocol.rs
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DcsCommand {
    DeviceAction {
        id: String,
        payload: DeviceActionPayload,
    },
    CommSend {
        id: String,
        payload: CommSendPayload,
    },
    QueryState {
        id: String,
        payload: QueryStatePayload,
    },
}

#[derive(Debug, Serialize)]
pub struct DeviceActionPayload {
    pub device: u32,
    pub command: u32,
    pub value: f64,
}

#[derive(Debug, Deserialize)]
pub struct DcsResponse {
    pub id: String,
    pub success: bool,
    pub error: Option<String>,
    pub data: Option<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DcsEvent {
    StateUpdate { payload: serde_json::Value },
    Message { payload: MessagePayload },
    MissionChange { payload: MissionPayload },
}
```

```rust
// server.rs
use tokio::net::{TcpListener, TcpStream};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::mpsc;

pub struct DcsLuaServer {
    port: u16,
    command_tx: mpsc::Sender<DcsCommand>,
    response_rx: mpsc::Receiver<DcsResponse>,
}

impl DcsLuaServer {
    pub async fn run(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        let listener = TcpListener::bind(format!("127.0.0.1:{}", self.port)).await?;
        log::info!("DCS Lua server listening on port {}", self.port);
        
        loop {
            let (socket, addr) = listener.accept().await?;
            log::info!("DCS connected from {}", addr);
            self.handle_connection(socket).await?;
        }
    }
    
    async fn handle_connection(&mut self, socket: TcpStream) -> Result<(), Box<dyn std::error::Error>> {
        let (reader, mut writer) = socket.into_split();
        let mut reader = BufReader::new(reader);
        let mut line = String::new();
        
        loop {
            line.clear();
            match reader.read_line(&mut line).await? {
                0 => break, // Connection closed
                _ => {
                    let event: DcsEvent = serde_json::from_str(&line)?;
                    self.handle_event(event).await?;
                }
            }
        }
        
        Ok(())
    }
}
```

### Integration with CoreRuntime

```rust
// In core/src/main.rs or runtime module

pub struct CoreRuntime {
    // ... existing fields ...
    dcs_lua_server: Option<DcsLuaServer>,
    dcs_command_tx: mpsc::Sender<DcsCommand>,
    dcs_event_rx: mpsc::Receiver<DcsEvent>,
}

impl CoreRuntime {
    pub async fn run(&mut self) {
        loop {
            tokio::select! {
                // Existing: DCS-BIOS telemetry
                Some(frame) = self.dcs_bios_rx.recv() => {
                    self.handle_telemetry(frame);
                }
                
                // Existing: Agent WebSocket
                Some(msg) = self.agent_rx.recv() => {
                    self.handle_agent_message(msg).await;
                }
                
                // NEW: DCS Lua events
                Some(event) = self.dcs_event_rx.recv() => {
                    self.handle_dcs_event(event).await;
                }
                
                // Graceful shutdown
                _ = tokio::signal::ctrl_c() => {
                    break;
                }
            }
        }
    }
}
```

## File Changes

| File | Action |
|------|--------|
| `scripts/dcs/JarvisExport.lua` | Create |
| `core/src/dcs_lua/mod.rs` | Create |
| `core/src/dcs_lua/server.rs` | Create |
| `core/src/dcs_lua/protocol.rs` | Create |
| `core/src/dcs_lua/commands.rs` | Create |
| `core/src/main.rs` | Update (add DCS Lua integration) |
| `core/Cargo.toml` | Update (may need new deps) |

## Testing

### Unit Tests

- Protocol serialization/deserialization
- Command builder functions
- Response parsing

### Integration Tests

1. **Echo test:** Core sends command → Lua receives → Lua sends response → Core receives
2. **Device action test:** Send Jester wheel open command → Verify execution
3. **Reconnection test:** Kill connection → Verify auto-reconnect

### Manual Testing

1. Install `JarvisExport.lua` to DCS
2. Start Core with DCS Lua server enabled
3. Start DCS World
4. Verify connection in Core logs
5. Send test command (e.g., toggle a cockpit switch)

## Success Criteria

- [x] TCP connection established between Core and DCS
- [x] Commands sent from Core execute in DCS
- [x] Responses received and correlated to commands
- [x] Auto-reconnect on connection loss
- [ ] No performance impact on DCS (< 1ms per frame) — needs testing

## Risks

| Risk | Mitigation |
|------|------------|
| LuaSocket not available | Bundle with script or document installation |
| DCS sandbox restrictions | Test with actual DCS, not assumptions |
| Performance impact | Non-blocking I/O, minimal per-frame work |
| Anticheat concerns | Document multiplayer implications |

## Next Steps

After Phase 21 is complete:
- **Phase 23:** Use `DeviceAction` to control Jester (Device 62)
- **Phase 22:** Implement comm menu automation
- **Phase 24:** Add state query commands for mission context
