- Created VAICOM module structure in core/src/vaicom/mod.rs.
- Registered vaicom module in core/src/main.rs.
- Note: Rust builds on Windows should use VS Dev Shell to avoid linker issues with Git's link.exe.
- Defined VAICOM protocol types (VaicomCommand, StateChunk, RadioEvent) in core/src/vaicom/protocol.rs.
- Implemented Serde-based serialization/deserialization with unit tests covering specific JSON examples.
- Handled Windows linker issues by explicitly prepending MSVC link.exe to PATH during tests.
- Implemented VAICOM radio event listener on port 44111.
- Converts RadioEvent to internal MessagePayload for overlay subtitles.
- Only processes events with domsg: true as they represent new message starts.

### VAICOM State Protocol
- Port: 33492
- Chunks: 12 chunks sent per frame update.
- Completion: Chunk CID 12 marks the end of a state frame.
- Relevant Chunks:
  - CID 1: Player/Flight data
  - CID 2: Theatre and Mission name
  - CID 4: Recipients/Units
  - CID 11: AIRIO data
- Assembly Logic: Use a HashMap to store chunks by CID and extract when CID 12 arrives. Clear buffer after extraction.

### VAICOM Command Sender
- Port: 33491
- Implemented `VaicomClient` in `core/src/vaicom/client.rs`.
- Supported Commands: `AiComms`, `DeviceControl`, `RequestUpdate`.
- All commands include `"client": "JARVIS"`.
- Uses `tokio::net::UdpSocket` for non-blocking fire-and-forget sending.
- Implemented Jester command routing to VAICOM in core/src/vaicom/jester.rs.
- Updated VaicomCommand::DeviceControl to support extsequence and devsequence for batch actions.
- Mapped Jester internal sequences to Device 62 with Command 3550 (Open) + slice indices (3551-3558).
- Implemented mapping from Jarvis comm intents to VAICOM wMsg IDs in `core/src/vaicom/intents.rs`.
- Added `execute_comm_intent` helper to send AI comms commands via `VaicomClient`.
- Mappings include dcsid strings and wMsg numbers for 12 core intents.
### VAICOM Integration

- Added `--vaicom` CLI flag to `main.rs` using `clap`.
- `CoreRuntime` now supports `vaicom_mode` and holds an optional `VaicomClient`.
- When `vaicom_mode` is enabled:
  - `VaicomStateListener` and `VaicomEventListener` are started.
  - `run_vaicom_manager` task handles routing `DcsCommand` to `VaicomClient`.
  - Comm intents (`COMMS.*`) and Jester commands (`JESTER.*`) are routed to VAICOM.
  - VAICOM radio messages are converted to overlay subtitles.
- Routing logic in `runtime.rs` ensures that `dcs_lua_server` does not consume commands when VAICOM is active, but still runs for its own events.
- Fixed `VaicomStateListener` to emit state updates via a channel.
- Fixed `VaicomEventListener` and `VaicomStateListener` imports/exports.

### Deprecation of Legacy Lua Hooks
- Moved `scripts/dcs/JarvisHook.lua` and `scripts/dcs/Jarvis/` to `scripts/dcs/deprecated/`.
- Updated `scripts/install-dcs-scripts.ps1` to require `-LegacyLua` switch for installation.
- Default behavior now points users toward VAICOM PRO as the primary integration method.
- Updated `docs/getting-started.md` and `docs/roadmap/README.md` to reflect the new integration standard.
