# Design: Persistent Core Loop

> **Status:** Implemented
> **Implementation:** `crates/kiki-runtime/src/mod.rs` (tokio async runtime)
> **Priority:** HIGH
> **Component:** crates/kiki-tools/src/cli/main.rs, crates/kiki-runtime/src/mod.rs

## Problem

The current core runs once and exits. For a functional voice companion, the core must:
1. Continuously receive DCS-BIOS telemetry
2. Maintain persistent WebSocket connection with agent service
3. Update context snapshot in real-time (~10-30 Hz)
4. Process incoming tool requests from agent

## Design

### Main Loop Architecture

```
┌─────────────────────────────────────────────────────────────────┐
│                        Main Thread                               │
├─────────────────────────────────────────────────────────────────┤
│                                                                  │
│  ┌──────────────────┐                                           │
│  │ DCS-BIOS Thread  │──┐                                        │
│  │ (UDP Multicast)  │  │                                        │
│  └──────────────────┘  │  Channel                               │
│                        ▼                                         │
│                 ┌─────────────┐                                  │
│                 │   Main      │                                  │
│                 │   Loop      │◄──────┐                         │
│                 │  (select!)  │       │                         │
│                 └──────┬──────┘       │                         │
│                        │              │                         │
│  ┌──────────────────┐  │  Channel     │                         │
│  │ WebSocket Thread │◄─┘              │                         │
│  │ (Agent IPC)      │─────────────────┘                         │
│  └──────────────────┘   Tool Requests                           │
│                                                                  │
└─────────────────────────────────────────────────────────────────┘
```

### Components

1. **DCS-BIOS Receiver Thread**
   - Listens on UDP multicast 239.255.50.10:5010
   - Parses frames, updates memory map
   - Sends `TelemetryUpdate` to main loop via channel

2. **WebSocket Server Thread**
   - Accepts agent connection on ws://127.0.0.1:7200
   - Receives tool requests, forwards to main loop
   - Sends tool responses back to agent

3. **Main Loop**
   - Uses `tokio::select!` to handle multiple event sources
   - Updates `ContextSnapshot` on telemetry changes
   - Evaluates rules on context changes
   - Processes tool requests with current context
   - Rate-limits overlay updates

### Event Types

```rust
enum CoreEvent {
    Telemetry(F14Telemetry),
    ToolRequest(ToolRequest),
    AgentConnected,
    AgentDisconnected,
    Shutdown,
}
```

### Rate Limiting

- Telemetry updates: Process all, but only re-evaluate rules at 10 Hz max
- Overlay updates: Debounce to 5 Hz max
- Coaching callouts: Cooldown per callout type (configurable, default 5s)

### Graceful Shutdown

- Handle SIGINT/SIGTERM (Ctrl+C on Windows)
- Drain pending messages
- Close WebSocket connections cleanly
- Log shutdown event

## Implementation Steps

1. Add `tokio` runtime to core
2. Convert `UdpListener` to async channel-based
3. Convert WebSocket server to async
4. Implement main loop with `select!`
5. Add shutdown handling
6. Add health check endpoint

## Dependencies

```toml
[dependencies]
tokio = { version = "1", features = ["full"] }
tokio-tungstenite = "0.21"
```

## Success Criteria

- [ ] Core runs continuously until Ctrl+C
- [ ] Telemetry updates flow to context snapshot
- [ ] Agent can connect/disconnect without core restart
- [ ] Tool requests processed with current context
- [ ] Clean shutdown with no hanging threads
