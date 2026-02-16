# DCS-BIOS Address Validation & Memory Management

This document records the findings and design decisions from the F-14 telemetry refactoring that established the DCS-BIOS catalog as the single source of truth.

## Address Truth Table

The following addresses were found to be out of sync between the hardcoded implementation, the catalog generator, and the DCS-BIOS runtime JSON.

| Control ID | Old Address | Correct Address | Correct Mask | Correct Shift | Source of Truth |
|------------|-------------|-----------------|--------------|---------------|-----------------|
| `EXT_WOW_NOSE` | 0x143C | **0x1478** | 0x0004 | 2 | Runtime JSON |
| `EXT_WOW_LEFT` | 0x143C | **0x1478** | 0x0008 | 3 | Runtime JSON |
| `EXT_WOW_RIGHT` | 0x143C | **0x1478** | 0x0010 | 4 | Runtime JSON |
| `EXT_HOOK` | 0x149E | **0x14B8** | 0x0001 | 0 | Runtime JSON |

### Verification Method
These addresses were verified by capturing raw UDP multicasts from DCS World while cycling the landing gear and tailhook on the ramp. The captured bytes were compared against the DCS-BIOS `F-14-runtime.json` (exported from the game's LiveView).

## Gap-Based Memory Reset

### The Problem
DCS-BIOS uses a 64KB shared memory model. Updates are sent as partial writes to this buffer. An "end-of-cycle" marker (address `0x0000`, length `0`) is sent at the end of every update cycle (~30Hz).

Initially, the parser reset the memory map every cycle. This caused "flickering" state:
1. Cycle N: Data for `ALTITUDE` is sent.
2. Cycle N+1: `ALTITUDE` has not changed, so no data is sent.
3. Reset: Memory is zeroed.
4. Result: `ALTITUDE` drops to 0 until the next change is sent.

### The Solution
We implemented a **Gap-Based Reset**:
- The memory map is NOT cleared on every cycle.
- A timer tracks the last time ANY data was received.
- If no data is received for **5 seconds**, the memory map is zeroed.

### Rationale
- **Stability**: Telemetry values remain stable between updates.
- **DCS Crashes/Pauses**: If DCS crashes or the mission ends, the 5-second timeout ensures the "zombie" state is cleared and the system returns to `Startup` phase.
- **Performance**: Zeroing 64KB at 30Hz is unnecessary CPU pressure. Zeroing once per 5 seconds of inactivity is negligible.

## Catalog Validation
To prevent future drift, a regression test (`src/adapters/dcs_bios/runtime_json_tests.rs`) was added. It performs the following checks:
1. Loads the embedded `f14-catalog.json`.
2. Loads the reference `test-data/dcs-bios/F-14-runtime.json`.
3. Asserts that every control used by `F14Telemetry` has an address, mask, and shift that matches the runtime truth.
