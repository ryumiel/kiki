# DCS-BIOS Adapter

## Purpose

The `dcs_bios` module handles the communication with DCS World via the DCS-BIOS protocol. It provides:

- Binary protocol parsing (sync detection, block updates)
- F-14B telemetry extraction using a catalog-driven approach
- UDP multicast listener for real-time data ingestion
- Replay and checkpoint testing facilities for telemetry validation

## Public API / Entry Points

### Core Components

- `DcsBiosParser`: State machine for parsing the DCS-BIOS binary stream.
- `F14Telemetry`: Primary structure for extracting and holding F-14 cockpit state.
- `UdpListener`: Handles receiving DCS-BIOS data over the network (239.255.50.10:5010).

### Key Functions

```rust
// Telemetry extraction
pub fn extract_from_memory(memory: &[u8]) -> F14Telemetry

// Protocol parser
pub fn process_byte(&mut self, byte: u8) -> Vec<ParserEvent>

// Testing
pub fn run_checkpoint_test(checkpoint: &FlightCheckpoint) -> CheckpointResult
pub fn run_replay_test(harness: &mut ReplayHarness, data: &[u8])
```

## Dependencies

### Internal
- `contracts/f14-catalog.json`: Authoritative address map for F-14 controls.

### External
- `serde`, `serde_json`: Catalog deserialization.
- `socket2`: UDP multicast configuration.

## Quickstart

### Extracting Telemetry

```rust
use kiki_dcs::dcs_bios::F14Telemetry;

// memory is a 64KB buffer maintained by DcsBiosParser
let telemetry = F14Telemetry::extract_from_memory(&memory);

if let Some(ias) = telemetry.to_indicated_airspeed_kts() {
    println!("Airspeed: {} knots", ias);
}
```

## Architecture

See [architecture.md](architecture.md) for design decisions, address validation logic, and memory management.

## Supporting Docs

- [f14-gauge-reading.md](f14-gauge-reading.md) — F-14 gauge denormalization notes, calibration guidance, and the proposed LUT model
- [f14-cockpit-instrument-reference.md](f14-cockpit-instrument-reference.md) — visual cockpit instrument reference used to calibrate and validate F-14 gauge denormalization
- [testing-infrastructure.md](testing-infrastructure.md) — upstream DCS-BIOS test harness notes and mock exporter guidance

## Testing

Run dcs-bios module tests:
```bash
cargo test -p kiki-dcs dcs_bios
```

Validate catalog against runtime JSON:
```bash
cargo test -p kiki-dcs runtime_json_tests
```
