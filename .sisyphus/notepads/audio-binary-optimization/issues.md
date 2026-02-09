# Known Issues: Audio Binary Optimization

## Issue 1: Silent Binary Frame Drop (PRE-IMPLEMENTATION)
- **Location**: `runtime.rs:700` — `_ => {}` catch-all in WS read loop
- **Problem**: Currently silently drops all `Message::Binary` frames (no error, no log)
- **Impact**: If agent sends binary before core updated → audio vanishes silently
- **Resolution**: Task 2 adds `Message::Binary` arm FIRST, before Task 3 (sender) runs
- **Status**: Known, mitigated by task ordering

## Issue 2: Base64 Crate Dependency
- **Location**: `playback.rs` uses `base64` crate
- **Problem**: After removing base64 decode, might be unused
- **Resolution**: Task 2 checks if other modules use it before removing from Cargo.toml
- **Status**: To be checked during implementation
