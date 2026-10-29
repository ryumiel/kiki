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
five-second gap without a completed protocol update is treated as the reset condition so cockpit state does
not flicker between partial updates.

`IngestCoordinator::observed_control_value` is the receipt-aware reader for
consumers that need current receipt evidence. It returns a value only after the control's complete output range was
received since reset and since the most recent expired telemetry connection.
On connectivity expiry, receipt provenance is cleared without changing parser
memory, so a frame that began before expiry cannot certify old bytes after
traffic resumes. The runtime uses this reader for the bounded checklist
gear-lamp predicate. `extract_bios_map` also uses this receipt-aware reader;
uninitialized/expired fields are absent rather than default-valued. Receipt
evidence alone does not certify engineering conversion or checklist completion.
F-14 gauge interpretation belongs to `reconstruction`, whose source-bound API
retains all output indices and makes unavailable mappings explicit. The flat
map omits profile-controlled analogue outputs, including the BINGO display, because
it cannot carry their source applicability. Raw parser memory remains available.

The version-2 [runtime profile](../../../../contracts/aircraft/f-14/gauge-reconstruction.json)
contains the mappings and guards consumed by reconstruction. Its source identity
records remain runtime data because `GaugeSource` publishes that identity.
Shared qualification IDs resolve to the same consumer-facing reasons as the
per-channel text they replace. The separate
[evidence data](../../../../docs/knowledge/f14-gauge-evidence.json) owns
investigation metadata, shared validation narratives, empirical derivations and
geometry provenance assertions. Stable channel/source IDs join the artifacts;
provenance tests check their agreement. Production reconstruction does not load
or embed the evidence artifact. Raw domains and other values used to evaluate
or qualify a reading remain in the runtime profile.

The guarded API evaluates supported numerical curves in draw-argument coordinates,
after exporter/helper, exact output, aircraft identity/version, draw bindings and
model/artwork checks. Instrument assets are checked per channel and required
dependency; a missing or changed instrument-specific asset does not disable
unrelated gauges. Shared exporter and aircraft identity checks remain global.
Curve lookup stays within its declared domain, allowing a qualified export-bin
overlap at registered endpoints; empirical engine curves include
explicitly qualified extrapolated regions. Cyclic quantities wrap explicitly.
RIO IAS/Mach uses only its own needle/card inputs with the shared coupled scale
and visibility rules. Countermeasure composites reuse forward decimal carry
reconstruction at one-count resolution; their rounded getters are diagnostic. An absent or incompatible optional getter
catalog entry does not suppress a complete composite; every required drum still
passes its own catalog, source and freshness checks.
The same unit-resolution decoder serves ammunition, signed gun lead and RIO
recording minutes. Gun lead requires its separate sign endpoint. Recording
minutes is anchored on the high drum and requires all three drum receipts;
it describes the display even though the manual marks AVTR unmodelled.
Explicit reviewed `lamp` channels require a single max-one integer output and
report the installed helper's thresholded lit/unlit indication. Their exact packed
output, shared exporter/aircraft guards and freshness remain required; unrelated
instrument artwork does not gate them. Lamp state does not establish equipment
health or datalink reception, and a flashing caution can be unlit between pulses.
The private `control` method publishes 169 reviewed checklist/configuration enum
positions. Its explicit identifier/label table and profile output maxima must
agree. It retains exact packed-output, shared source and fresh-receipt guards,
with model dependencies only for thirteen controls requiring model evidence for label order or draw domain.
Air-source, HUD-mode and navigation-steering selected-button readings remain
independent; missing or conflicting bits never imply composite OFF or TAKEOFF
states. Legacy decoded control integers and booleans remain
available; the guarded category provides source-qualified interpretation. Selected
positions never by themselves establish actual operation or checklist completion.
Seat-arming categories use the reviewed 404/498 lever bindings, not the separate
2503/2504 float aliases. Crew and landing control enums describe indicated
selection, not exact settled geometry, ejection events or actuator position.
The private `channel` method decodes AN/ARA-63 selection as index plus one and
pilot/RIO TACAN number as ten times the outer index plus the inner index. Each
required input passes the ordinary source/catalog/receipt checks. Literal
TACAN settings 000–129 remain available independently of X/Y, power and reception.
These discrete selectors do not use animated-drum carry logic; legacy raw enums
remain available.
Weapon configuration uses eight independent status lamps, not momentary button
travel. Radio preset-knob phases remain raw because they do not uniquely
identify the selected preset. The private `radio_preset` method instead parses
the two seven-character display strings in fresh PRESET/powered context, with
pilot READ inactive. It retains raw strings and reports displayed preset only;
frequency/blank/error text and programming/test modes do not become channels.
The private `setting` method handles 26 reviewed numeric selector/digit rows:
fixed tables and guarded decimal compositions. It preserves legacy raw indices
and distinguishes selected settings from operating ranges, full datalink address,
actual RF frequency and release timing. IFF digits follow installed draw bounds,
not normalized keyboard action values. Countermeasure load-type order additionally
pins the inspected roller texture; TID option lamps retain their gated-zone semantics.
Named selector categories decode reviewed enums independently of numerical
readings. Fuel selector 0/1/2 names EXT/FEED/WING after a live command-to-draw
comparison; missing context retains unknown group without suppressing quantity.
RIO BDHI OFF publishes qualified source context with transferred polarity;
model/render checks found no visible RIO flag response, including default livery.
These categories retain source/catalog/aircraft/receipt checks without unrelated
artwork dependencies. HCU button states do not infer a complete mode or operation.
Categorical panel readings preserve station glyphs, altimeter backup mode,
TACAN lamp/authority indications, intended HSD BIT state and RIO roller labels.
Rollers use geometry-qualified readable intervals instead of exact detents;
blank and intermediate positions remain explicit. STBY does not gate altitude.
Selected IAS bugs retain station-specific curves; selected Mach and latitude
references use registered printed segments, preserving unprinted gaps and
their own endpoint rules. Elevation and AHRS source/mode context is optional
metadata, separate from the indicated coordinate and its required asset guards.
RIO clock and flight instruments reuse source-matched pilot scales with their
own inputs. Counter dispatch normalizes the algorithm name while resolving every
dependency in the requested cockpit. RIO clock hand roles follow model evidence,
not misleading exporter suffixes; RIO standby roll reverses the pilot animation
sign. Unexported RIO symbol trim leaves pitch at its qualified neutral-reference
base. RIO range uses a source-declared OFF gate without claiming verified glyph
visibility. See the canonical gauge evidence for the binding comparisons.
Standby pitch uses private model geometry to add the relative painted-scale
displacement caused by symbol trim, including roll dependence. This is a qualified
orthographic estimate anchored to the established base pitch. Missing optional
roll/trim context or an intersection outside registered paint retains that base
with an explicit qualification; it does not bypass OFF or source checks.
Tilted standby compass heading uses the renderer-confirmed rotation order and
the fixed index mesh. Its qualified tilt correction compares the posed painted
scale with zero tilt at the same roll, preserving continuity at neutral tilt.
Missing or ambiguous visible reference-row intersections remain unavailable.
OFF/test gates and coupled card inputs independently require matching catalog
outputs and initialized, non-expired receipts. These are latest completed records,
not an atomic simulator snapshot. Status and reason distinguish rendered indication
from sensor accuracy or reception validity. The API currently feeds gauge-capture
diagnostics and runtime `gauges` publication. The world model withdraws readings
on source expiry and replaces the entire batch on each telemetry update.
