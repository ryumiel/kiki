# DCS-BIOS Adapter Architecture

## Data Flow

```
┌───────────┐      ┌──────────────┐      ┌───────────────┐
│ DCS World │ UDP  │ UdpListener  │ Byte │ DcsBiosParser │
│ (Export)  ├─────►│ (Multicast)  ├─────►│ (Sync/Frame)  │
└───────────┘ 5010 └──────────────┘ Stream└──────┬────────┘
                                                 │
                                                 ▼
┌───────────────┐      ┌────────────────┐      ┌───────────┐
│ F14Telemetry  │ Addr │  f14-catalog   │ Mem  │  64KB     │
│ (Extraction)  │◄─────┤ (Lookup Map)   │◄─────┤ Memory Map│
└──────┬────────┘ Map  └────────────────┘ Map  └───────────┘
       │
       ▼
┌───────────────┐
│ Unified State │
│ (Core Runtime)│
└───────────────┘
```

## Key Decisions

### 1. Catalog as Single Source of Truth

**Decision:** Eliminate hardcoded memory addresses in `telemetry.rs` and rely exclusively on `contracts/f14-catalog.json`.
**Rationale:** 
- Prevents desync between implementation and protocol definitions.
- Allows updating telemetry points without recompiling code (in development).
- Enables automated validation against DCS-BIOS runtime JSON exports.

### 2. Gap-Based Memory Reset

**Decision:** Reset the 64KB memory map only after 5 seconds of silence, rather than every frame.
**Rationale:** 
- DCS-BIOS sends "end-of-cycle" markers (address 0x0000, length 0) 30 times per second. 
- Zeroing 64KB at 30Hz would cause flickering in telemetry values that are only updated occasionally.
- 5-second gap detection (using `Instant::now()`) reliably identifies simulation pauses or crashes.

### 3. Address corrections are catalog-driven, not hardcoded

The F-14 telemetry refactor corrected several address assumptions that had
drifted away from the runtime JSON export. Those corrections now live in the
catalog generation and validation path rather than in hardcoded extraction
logic.

| Control ID | Correct address | Mask | Shift |
|------------|-----------------|------|-------|
| `EXT_WOW_NOSE` | `0x1478` | `0x0004` | `2` |
| `EXT_WOW_LEFT` | `0x1478` | `0x0008` | `3` |
| `EXT_WOW_RIGHT` | `0x1478` | `0x0010` | `4` |
| `EXT_HOOK` | `0x14B8` | `0x0001` | `0` |

These values are verified against the reference runtime export in
`test-data/dcs-bios/F-14-runtime.json`.

### 4. Build-Time Catalog Inclusion

**Decision:** Use `include_str!` to embed the catalog JSON into the binary.
**Rationale:**
- Zero runtime I/O overhead for loading metadata.
- Ensures the binary always has a compatible version of the catalog.
- Simplifies deployment as a single headless executable.

### 5. BiosMemorySource Trait and BiosSnapshot Production

**Decision:** `DcsBiosParser` implements the `BiosMemorySource` trait from
`kiki-core`, and `IngestCoordinator` produces `HashMap<String, ControlValue>`
via the generic extraction pipeline.
**Rationale:**
- Lets `kiki-api` depend on the trait rather than on `DcsBiosParser` directly,
  removing the production `kiki-dcs` dependency from the API layer.
- `DcsBiosParser::parse_packet` (inherent method returning `Vec<ParsedUpdate>`)
  is delegated from the trait's `parse_packet(&mut self, &[u8])` method, which
  discards the return value since `DeltaEngine` only reads memory snapshots.

## Non-Obvious Constraints

- **End-of-Cycle Logic**: The parser detects address 0x0000 with length 0 as the signal that a full cockpit update has been sent. This triggers the `TelemetryUpdated` event.
- **Address Overlays**: Some controls (like WOW) require multiple address lookups and bit-masking. These are handled as derived properties in `F14Telemetry`.

## Failure Modes & Observability

- **Missing Catalog ID**: If a required control ID (defined in `telemetry.rs`) is missing from the catalog, the module will panic on startup.
- **Sync Loss**: If the parser loses synchronization with the 4-byte `0x55` sequence, it drops bytes until the next sync window is found.
- **Runtime Validation**: `runtime_json_tests.rs` compares the embedded catalog against a known-good DCS-BIOS export (`test-data/dcs-bios/F-14-runtime.json`) to detect regressions in address mapping.

The memory map is intentionally not cleared on each end-of-cycle marker. A
five-second no-data gap is treated as the reset condition so cockpit state does
not flicker between partial updates.

`IngestCoordinator::observed_control_value` is the receipt-aware reader for
consumers that need current evidence rather than a default-inclusive cockpit
snapshot. It returns a value only after the control's complete output range was
received since reset and since the most recent expired telemetry connection.
On connectivity expiry, receipt provenance is cleared without changing parser
memory, so a frame that began before expiry cannot certify old bytes after
traffic resumes. The runtime uses this reader for the bounded checklist
gear-lamp predicate. `extract_bios_map` remains the world-model snapshot path
and must not be used as completion evidence.
