# Plan: Implement "Chief, ground power on" and Mock DCS Test

## Context

### Original Request
The user wants to implement the voice command "Chief, ground power on" (Ground Power On) and test it without launching the full DCS simulator.

### Momus Review (High Accuracy - Iteration 22)
**Fixed Critical Gaps**:
1.  **Type Consistency**: Corrected `handle_connection_task` signature to accept `active_writer: Arc<RwLock<Option<(u64, mpsc::Sender<String>)>>>` (matching the struct definition).
2.  **Channel Specificity**: Explicitly defined `tokio::sync::broadcast::Receiver` vs `tokio::sync::mpsc::Sender`.
3.  **Non-Blocking Verification**: Defined objective test: Run trigger script *without* Mock DCS running. Assert immediate response + "Dropped" log.
4.  **Serialization**: Explicitly tasked `serde_json::to_string(&cmd)` in the dispatch loop.
5.  **Connected State**: Explicitly tasked removing `connected` field and deriving `is_connected()` from `active_writer`.

---

## Work Objectives

### Core Objective
Enable "Chief, ground power on" voice command and verify it sends the correct IPC message to DCS via a Mock DCS client.

### Concrete Deliverables
- [ ] Updated `shared/contracts/intents.json`.
- [ ] Updated `agent-service/src/livekit/xai-realtime.ts` (Enum + Prompt).
- [ ] **Refactored Core** (`server.rs`, `runtime.rs`) for async, non-blocking command dispatch.
- [ ] **Updated Core Logic** (`tool_bridge.rs`) to allow Ground Power without radio checks.
- [ ] Updated `scripts/dcs/JarvisHook.lua` (Mapping + Response Protocol Fix).
- [ ] New `scripts/mock-dcs.ts` (Responsive TCP Client).
- [ ] New `scripts/trigger-tool.ts` (WS Client).

### Definition of Done
- [ ] `scripts/mock-dcs.ts` logs receiving parsed JSON: `type === "comm_send"` and `payload.intent_id === "COMMS.GROUND_POWER_ON"`.
- [ ] Core logs: "Enqueued command [UUID]".
- [ ] Core logs: "[DCS-Lua] Response for ...".
- [ ] `cd agent-service && npm test` passes.
- [ ] `cargo test` passes.

### Must Have
- End-to-end flow: Tool Request -> Core -> ToolBridge (Bypass) -> DCS Dispatch -> IPC.
- Fully non-blocking dispatch (Core -> Server -> TCP).
- Response observability (via `type="response"` event logging).

### Prerequisites
- **Bun** (v1.0+) installed for running `scripts/*.ts`.

---

## Task Flow

```
1. Contracts -> 2. Agent -> 3. Core Refactor -> 4. DCS Hook
                                     ↘ 5. Test Scripts
```

## TODOs

- [x] 1. Define `COMMS.GROUND_POWER_ON` Contract

  **What to do**:
  - Edit `shared/contracts/intents.json`: Add `COMMS.GROUND_POWER_ON`.
  - Run `node scripts/generate-contracts.js`.
  - **Verify Changes**: Ensure `agent-service/src/contracts/index.ts` and `core/src/contracts/mod.rs` are updated.
  - **Fix Test Fallout**: Update `agent-service/src/transport/ws.test.ts` to include the new intent in `expectedIntents`.

  **Acceptance Criteria**:
  - [ ] `shared/contracts/intents.json` updated.
  - [ ] `cd agent-service && npm test` passes.

- [x] 2. Update Agent Tool Definition

  **What to do**:
  - Edit `agent-service/src/livekit/xai-realtime.ts`.
  - **Tool Spec**: Add `COMMS.GROUND_POWER_ON` to `execute_comm` -> `intent` enum.
  - **Prompt**: Update `DEFAULT_SESSION_CONFIG.instructions`:
    - Add: "For ground crew requests like 'Chief, ground power on', use execute_comm with intent COMMS.GROUND_POWER_ON."
  - **Constraint**: Do NOT modify existing enum values (even if they drift from contracts).

  **Acceptance Criteria**:
  - [ ] Tool definition includes the new enum value.
  - [ ] Instructions mention ground power.

- [x] 3. Refactor Core for Command Dispatch

  **What to do**:
  - **Modify `core/src/dcs_lua/server.rs`**:
    - Remove `connected` field. Implement `is_connected()` by checking `active_writer.read().is_some()`.
    - Update `DcsLuaServer` struct: Replace `write_tx` with `active_writer: Arc<RwLock<Option<(u64, mpsc::Sender<String>)>>>`.
    - **Update `send_command`**: Read lock `active_writer`. If `Some((_, tx))`, send. If `None`, return error "Not connected".
      - *Note*: `send_command` remains synchronous (awaits response via pending channel).
    - Update `DcsLuaServer::run` to accept `mut command_rx: mpsc::Receiver<DcsCommand>`.
    - **Refactor Loop**:
      - Create free function `async fn handle_connection_task(id: u64, stream: TcpStream, shutdown: broadcast::Receiver<()>, event_tx: mpsc::Sender<DcsEvent>, pending: Arc<RwLock<HashMap<String, mpsc::Sender<DcsResponse>>>>, writer: Arc<RwLock<Option<(u64, mpsc::Sender<String>)>>>)`.
        - Inside `handle_connection_task`:
          - **Preserve**: Read loop, newline framing logic, `IncomingMessage::parse`.
          - **Response Routing**:
            - If `IncomingMessage::Event(DcsEvent::Response(r))`: Forward to `event_tx` AND resolve `pending_commands` (satisfying `send_command`).
            - If `IncomingMessage::Response(r)` (legacy): Resolve `pending_commands`.
          - Create channel `(tx, rx)` (capacity 32).
          - Set `writer` to `Some((id, tx))` (write lock). **Rule**: Last writer wins.
          - Spawn writer task (reads `rx`, writes to `stream` with `\n`).
          - On loop exit/error: Check `writer`. If ID matches `id`, set to `None`.
      - In `run`: `tokio::spawn(handle_connection_task(id, ..., active_writer.clone()))`.
      - In `run` loop: `Some(cmd) = command_rx.recv()`:
        - Get `active_writer` read lock.
        - If `Some((_, tx))`:
          - `let json = serde_json::to_string(&cmd).unwrap_or_default();`
          - `tx.try_send(json)`.
          - If full/closed: Log `[DcsLua] Dropped: Writer Queue Full/Closed`.
        - If `None`: Log `[DcsLua] Dropped: No active connection`.
  - **Modify `core/src/runtime.rs`**:
    - In `run()`: Create `(command_tx, command_rx) = mpsc::channel::<DcsCommand>(32)`.
    - Update `CoreRuntime` struct to hold `command_tx`.
    - Update `CoreRuntime::new` signature to accept `command_tx`.
    - Update initialization: `let runtime = Arc::new(RwLock::new(CoreRuntime::new(command_tx)));`.
    - Pass `command_rx` to `run_dcs_lua_server` (update signature).
    - **Dispatch Logic**: In `process_tool_request`:
      - If `response.executed` AND intent starts with `COMMS.`:
        - **Decision**: Intentionally dispatch ALL `COMMS.*` intents. Unmapped intents will return errors from DCS (logged by Core).
        - `use crate::dcs_lua::commands::DcsCommandBuilder;`
        - `let cmd = DcsCommandBuilder::comm_send_intent(&intent, None);`
        - **Logging**: Pattern match `DcsCommand::CommSend { id, .. }` to log `[Core] Enqueued command {id}`.
        - `self.command_tx.try_send(cmd)`
        - If `try_send` fails (Full/Closed), log warning `[Core] Dropped: Command Queue Full`.

  **Acceptance Criteria**:
  - [ ] `cargo build` passes.
  - [ ] `CoreRuntime` dispatches commands without blocking.
  - [ ] Existing event parsing/forwarding is preserved.
  - [ ] `active_writer` handles race conditions via ID check.

- [x] 4. Bypass Radio Checks for Ground Power

  **What to do**:
  - Edit `core/src/tool_bridge.rs`.
  - In `evaluate_comms` method (which returns `Option<String>`):
    - **Crucial**: Insert check at the very top of function.
    - `if request.intent == "COMMS.GROUND_POWER_ON" { return None; }`.
    - This bypasses `phase_confidence` and `radio` checks, returning `None` (no blocking reason).
  - **Verification**: Add a unit test in `core/src/tool_bridge.rs` (module `tests`) that calls `evaluate_comms` with `COMMS.GROUND_POWER_ON`.
    - Use `tests::make_request` helper.
    - Use `tests::snapshot_with_radio(false, 0.0)` helper (no radio, 0.0 confidence).
    - Assert result is `None`.

  **Acceptance Criteria**:
  - [ ] `cargo test` passes.

- [x] 5. Create Mock DCS Client (Responsive)

  **What to do**:
  - Create `scripts/mock-dcs.ts` using **Bun built-in modules ONLY** (`Bun.connect` or `node:net`).
  - Connect to `127.0.0.1:44100`.
  - Send Handshake: `{"type":"hello", "version":"1.2.0", "source":"dcs"}` (newline delimited).
  - **Buffering**: Implement line buffering.
  - On complete line:
    - Parse JSON.
    - If `type === "comm_send"`:
      - Log "MOCK: Received comm_send ID [id]".
      - **Response Strategy**: Send `{"type": "response", "id": id, "success": true}`.
      - *Reasoning*: Including `type: "response"` ensures `IncomingMessage::parse` treats it as an Event (Typed), triggering the logger in `runtime.rs`.

  **Acceptance Criteria**:
  - [ ] Connects to Core.
  - [ ] Responds with `type: "response"`.

- [x] 6. Update DCS Hook Mapping & Protocol

  **What to do**:
  - Edit `scripts/dcs/JarvisHook.lua`.
  - **Mapping**: Add `["COMMS.GROUND_POWER_ON"] = {8, 2, 1}` to `COMM_MAPPINGS`.
  - **Protocol Fix**: In `jarvis.processCommand`, update the response construction table to include `type = "response"`.
  - **Conflict Note**: This duplicates the key sequence for `AWACS_DECLARE`. This is accepted for now. Verification is purely IPC based.

  **Acceptance Criteria**:
  - [ ] Lua table updated.
  - [ ] Lua response payload includes `type="response"`.

- [x] 7. End-to-End Verification (Trigger)

  **What to do**:
  - Create `scripts/trigger-tool.ts` using **Bun global WebSocket**.
  - Connect WS `ws://127.0.0.1:7200`.
  - **Protocol**:
    1. Read Server Handshake (expect `role: "core"`).
    2. Send `{"type":"handshake", "version":"0.1.0", "role":"agent"}`.
    3. **Readiness Check**: Wait 500ms.
    4. Send Tool Request (Ground Power):
       ```json
       {
         "type": "tool_request",
         "payload": {
           "version": "0.1.0",
           "intent": "COMMS.GROUND_POWER_ON",
           "contextId": "test-ctx",
           "payload": {}
         }
       }
       ```
    5. **Wait Loop**: Read messages until `msg.type === "tool_response"`. Ignore overlay/health messages. Timeout after 5s.
    6. Assert `payload.executed === true`.
  - Run verification:
    1. `cargo run -p naval-aviation-core`
    2. `bun scripts/mock-dcs.ts` (Wait for `[DCS-Lua] DCS connected` log in Core)
    3. `bun scripts/trigger-tool.ts`
  - **Non-Blocking Check**: Kill `mock-dcs.ts`. Run `trigger-tool.ts` again.
    - Assert `executed === true`.
    - Assert Core logs: `[DcsLua] Dropped: No active connection`.

  **Acceptance Criteria**:
  - [ ] Mock DCS logs `parsed.type === "comm_send"` and `parsed.payload.intent_id === "COMMS.GROUND_POWER_ON"`.
  - [ ] Trigger script receives `executed: true` (both with and without Mock DCS).
  - [ ] Core logs `[Core] Enqueued command` AND `[DCS-Lua] Response`.

- [x] 8. Manual Voice Verification (If xAI available)

  **What to do**:
  - Run Agent Service with xAI key.
  - Speak "Chief, ground power on".
  - Verify Agent logs: `[Function Call] execute_comm ... intent: "COMMS.GROUND_POWER_ON"`.
  - Verify Core logs: `[Core] Enqueued command`.

  **Acceptance Criteria**:
  - [ ] Checklist item verified.

---

## Success Criteria

### Verification Commands
```bash
# 1. Start Core
cargo run -p naval-aviation-core

# 2. Start Mock DCS
bun scripts/mock-dcs.ts

# 3. Trigger
bun scripts/trigger-tool.ts
```

### Final Checklist
- [ ] Core compiles and runs.
- [ ] Mock DCS receives command and sends response.
- [ ] Tests pass.
