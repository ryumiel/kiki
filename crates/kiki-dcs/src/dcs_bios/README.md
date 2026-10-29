# DCS-BIOS Adapter

## Purpose

The `dcs_bios` module handles communication with DCS World via the DCS-BIOS protocol. It provides:

- Binary protocol parsing (sync detection, block updates)
- Generic telemetry extraction driven by DCS-BIOS JSON definitions
- Gauge denormalization via per-aircraft lookup tables
- UDP multicast listener for real-time data ingestion
- Replay and checkpoint testing facilities for telemetry validation

## Public API / Entry Points

### Core Components

- `DcsBiosParser`: State machine for parsing the DCS-BIOS binary stream.
- `load_aircraft_controls()` / `ControlDef` / `OutputDef`: Generic JSON loader for any DCS-BIOS module.
- `DcsControlCatalog`: DCS-BIOS decoder for the Core subscription catalog boundary.
- `ControlValue` / `generic_extract`: Extract values from the memory map using loaded control definitions.
- `UdpListener`: Handles receiving DCS-BIOS data over the network (239.255.50.10:5010).
- `gauge_lut`: Denormalize 0-1 gauge readings to real-world units using per-aircraft LUTs.
- `reconstruction::GaugeReconstructor`: Read source-bound per-output diagnostics
  with raw values, export fractions, draw arguments and optional displayed
  readings. See the [capture runbook](../../../../docs/tools/gauge-capture.md).

The current F-14 LUTs lack calibration evidence and are retained for investigation
only. Unsupported analogue readings are absent from the legacy flat map, so raw
integers cannot masquerade as engineering values. The guarded reconstruction API
supports source-bound numerical indications, categorical states and carry-aware
counters, including BINGO. The [F-14 interpretation reference](../../../../docs/knowledge/f14-gauge-reconstruction.md)
owns coverage and evidence limits. Curves and counter assemblies pin inspected
sources, preserve raw outputs, and retain qualification in `status` and `reason`.
Dependent flags and moving-card inputs require matching catalog definitions and
current receipts. Unpromoted channels remain unavailable with raw diagnostics.
Gauge capture and runtime ingestion consume this API. Runtime publishes separate
`gauges` records in world state, with raw values and explicit unavailable reasons.
The ingest map includes only initialized, non-expired outputs; raw parser memory
remains available for diagnosis. The [evidence guide](../../../../docs/knowledge/f14-gauge-reconstruction.md)
describes source compatibility, supported indications and remaining limits.
The [runtime profile](../../../../contracts/aircraft/f-14/gauge-reconstruction.json)
contains evaluated mappings, guards, source identity and shared consumer
qualifications. The separate [evidence data](../../../../docs/knowledge/f14-gauge-evidence.json)
retains investigation and derivation details for provenance tests; it is not a
runtime dependency. See [architecture.md](architecture.md) for this boundary.

## Dependencies

### Internal
- `contracts/aircraft/{id}/gauge-luts.json`: Per-aircraft gauge denormalization tables.
- DCS-BIOS JSON files (from `third_party/dcs-bios`): Authoritative address maps for all aircraft modules.

### External
- `serde`, `serde_json`: JSON deserialization.
- `socket2`: UDP multicast configuration.

## Architecture

See [architecture.md](architecture.md) for design decisions, address validation logic, and memory management.

## Supporting Docs

- [testing-infrastructure.md](testing-infrastructure.md) -- upstream DCS-BIOS test harness notes and mock exporter guidance

## Testing

Run dcs-bios module tests:
```bash
cargo test -p kiki-dcs dcs_bios
```
