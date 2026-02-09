# Architectural Decisions: Audio Binary Optimization

## Decision 1: Binary Header Format
- **Decision**: Fixed 6-byte header (not variable-length)
- **Rationale**: Simplifies parsing, predictable memory layout, negligible overhead vs ~33% Base64 inflation
- **Trade-off**: Can't include variable-length fields like trace_id in header (acceptable - session-level correlation)

## Decision 2: ptt_channel Metadata Handling
- **Decision**: Send as JSON in initial `ptt_start` message, not in binary frames
- **Rationale**: Variable-length JSON structure doesn't fit fixed header; channel context doesn't change per chunk
- **Alternative Rejected**: Binary encoding of channel metadata (over-engineering for this use case)

## Decision 3: Clean Break (No Backward Compatibility)
- **Decision**: Both sides deploy together, no fallback to old JSON/Base64 format
- **Rationale**: Internal IPC under our control, no external consumers, simplifies implementation
- **Risk Mitigation**: Task 2 adds Message::Binary handler FIRST before any sender changes

## Decision 4: Keep base64 Crate (Task 2)
- **Decision**: Keep `base64` in both `Cargo.toml` files despite removing it from `playback.rs`
- **Rationale**: `runtime.rs` AudioResponse JSON handler still uses base64 for backwards compat during transition. `launcher/src-tauri/Cargo.toml` base64 dep may be removable after Task 3 completes the migration.
- **Safe to remove after**: Task 3 removes JSON AudioResponse path entirely
