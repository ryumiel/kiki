# ADR-015: Gauge Denormalization Tuning Infrastructure

## Context

Gauge denormalization converts DCS-BIOS normalized values (0.0–1.0) to real-world units (kts, psi, degC) via per-aircraft lookup tables. Today this system has three structural problems that make calibration painful:

1. **Compile-time embedding** — `gauge_lut.rs` uses `include_str!()` to bake `gauge-luts.json` into the binary at build time, stored in a `LazyLock`. Any LUT change requires a full `cargo build` + restart cycle.

2. **No raw/normalized visibility** — `extract_integer()` in `generic_extract.rs` computes the normalized value internally but only emits the denormalized `ControlValue::Float`. The raw u16 and normalized f32 are discarded. There is no way to see what DCS-BIOS actually sent vs. what the gauge displays.

3. **No tooling** — Calibration is entirely manual: fly in DCS, eyeball a gauge reading, edit JSON by hand, recompile, restart, repeat. There is no CLI command or interactive tool for inspecting or tuning gauge mappings.

The F-14B currently has 11 gauge LUTs (4 piecewise, 7 linear). As aircraft support expands, the calibration problem scales — each new aircraft needs its own set of LUTs, hand-fitted from cockpit observation.

### Goals

- Eliminate the recompile loop: editing a LUT should take effect within one DCS-BIOS frame cycle (~33ms).
- Make raw, normalized, and denormalized values simultaneously visible for any gauge control.
- Provide CLI tooling for inspecting, watching, and editing gauge mappings against live DCS data.
- Support a standalone workflow that works without the full Core runtime (for initial aircraft bring-up).

## Decision

LUT evaluation is a calibration-development tool, not evidence that an aircraft
indication is correct. The shipped F-14 tables are unverified estimates; the
source-bound reconstruction layer in `kiki-dcs` owns promotion to displayed
readings. Unsupported values are omitted from legacy telemetry maps and remain
available as raw diagnostics. See the [F-14 evidence guide](../knowledge/f14-gauge-reconstruction.md)
and [runtime reconstruction profile](../../contracts/aircraft/f-14/gauge-reconstruction.json).
The profile owns consumed mappings, source identity, guards and consumer
qualifications. Investigation and derivation details are retained separately in
[F-14 evidence data](../knowledge/f14-gauge-evidence.json), linked by stable IDs
and checked by provenance tests without becoming a runtime dependency.

Implement gauge tuning infrastructure as CLI tooling built on a runtime-loadable LUT foundation in `kiki-dcs`. All CLI commands are standalone (direct UDP + file I/O) except `gauge reload`, which triggers hot-reload via a dev-tier Tauri command.

---

### Detailed Design

### Shared Foundation: Runtime-Loadable Gauge LUTs

**Current state:** `gauge_lut.rs` uses `static GAUGE_LUTS: LazyLock<HashMap<String, ResolvedGauge>>` initialized from `include_str!()`.

**Change:** Replace with a runtime-loadable, hot-swappable LUT store.

```
gauge_lut.rs (current)                    gauge_lut.rs (proposed)
─────────────────────────                 ─────────────────────────
const JSON: &str = include_str!(...);     // Runtime-loaded; include_str! kept as fallback
static LUTS: LazyLock<HashMap<...>>;      static LUTS: OnceLock<ArcSwap<GaugeLutStore>>;
                                          
fn denormalize(id, norm) -> f32           fn denormalize(id, norm) -> f32
  // reads LazyLock                         // reads ArcSwap::load()

                                          fn denormalize_with_details(id, raw, max) -> GaugeReading
                                            // returns {raw, normalized, denormalized, units}

                                          fn reload(path) -> Result<(), Error>
                                            // parse file, validate, ArcSwap::store()

                                          fn current_config() -> Arc<GaugeLutStore>
                                            // snapshot for inspection
```

**Key design choices:**

1. **`ArcSwap` over `RwLock`** — The hot path (30Hz extraction for hundreds of controls) must remain lock-free. `ArcSwap` gives atomic pointer swap on reload with zero contention on the read path. The `arc-swap` crate is well-established and adds minimal overhead.

2. **`OnceLock` for initialization** — The LUT store must be initialized exactly once at startup with a file path. `OnceLock` enforces this. `reload()` can be called afterward to swap the contents.

3. **Fallback to embedded** — Keep `include_str!()` as a compile-time fallback. If no runtime LUT file is found at the expected path, fall back to the embedded version. This preserves the zero-config startup guarantee and prevents regressions for users who don't use the tuning workflow.

4. **Validation on reload** — The same validation rules (monotonic x-values, minimum 2 points) run on every reload. A malformed file is rejected with an error log; the previous good LUT remains active. No silent corruption.

**New type: `GaugeReading`**

```rust
/// Complete extraction result for a single gauge control.
pub struct GaugeReading {
    pub control_id: String,
    pub raw: u16,
    pub normalized: f32,
    pub denormalized: f32,
    pub units: String,        // "kts", "psi", "degC", "pct", etc.
    pub lut_type: LutType,    // Linear | Piecewise
}

pub enum LutType {
    Linear { scale: f32, offset: f32 },
    Piecewise { point_count: usize },
}
```

This is a `kiki-dcs`-internal type used by CLI tooling only. It does not cross crate boundaries to `kiki-core` or `kiki-api`.

**File path resolution:**

The runtime LUT file path follows the existing per-aircraft contract pattern, using the
canonical aircraft directory ID (e.g., `f-14`, not the variant name `F-14B`):
```
contracts/aircraft/{aircraft_id}/gauge-luts.json      (repo-relative, for dev)
{AppPaths.root}/aircraft/{aircraft_id}/gauge-luts.json (user override, for runtime tuning)
```

`AppPaths.root` resolves to `%APPDATA%\Kiki` on Windows (the only supported platform for
DCS modules). Resolution order: user override > repo-relative > embedded fallback.

---

### CLI Tooling

All gauge CLI commands live under `kiki-cli gauge`. Commands are organized by function.

#### Observation (standalone, direct UDP)

```
kiki-cli gauge listen [--aircraft f-14] [--ids <CONTROL_ID,...>] [--json]
```
Listens directly to DCS-BIOS UDP multicast (239.255.50.10:5010), loads DCS-BIOS JSON definitions from `third_party/dcs-bios/`, loads gauge LUTs from `contracts/aircraft/{aircraft_id}/gauge-luts.json`, and streams live `GaugeReading` to stdout.

Does **not** require a running Core. Uses the existing `UdpListener` from `kiki-dcs::dcs_bios::udp` and `IngestCoordinator` from `kiki-dcs::ingest`.

```
kiki-cli gauge listen --aircraft f-14 --ids PLT_AIRSPEED_NEEDLE
```
Output:
```
Listening on 239.255.50.10:5010 (standalone, no Core required)
Aircraft: f-14 (267 controls loaded, 11 gauge LUTs)

[12:34:56.100] PLT_AIRSPEED_NEEDLE  raw=26800  norm=0.409  denorm=287.3 kts
[12:34:56.350] PLT_AIRSPEED_NEEDLE  raw=26850  norm=0.410  denorm=287.9 kts
...
```

```
kiki-cli gauge watch <CONTROL_ID|--all> [--json]
```
Streams live gauge readings to stdout via direct DCS-BIOS UDP multicast. Equivalent to `gauge listen` with a single control filter, but with a simpler invocation for the common case.

Human-readable output:
```
[12:34:56] PLT_AIRSPEED_NEEDLE  raw=26800  norm=0.409  denorm=287.3 kts
[12:34:56] PLT_AIRSPEED_NEEDLE  raw=27100  norm=0.413  denorm=291.0 kts
[12:34:57] PLT_AIRSPEED_NEEDLE  raw=27400  norm=0.418  denorm=294.7 kts
```

JSON output (`--json`): one JSON object per line for piping to `jq` or other tools.

```
kiki-cli gauge discover --aircraft f-14 [--threshold 1]
```
Discovery mode for initial aircraft bring-up. Listens to DCS-BIOS and shows **all integer controls** that have `max_value > 1` and are actively changing, with their raw and normalized values. This helps identify which controls are gauge needles that need LUTs.

The `--threshold` flag filters to controls whose normalized value has changed by at least N% since the last display, reducing noise from jittery controls.

```
kiki-cli gauge snapshot --aircraft f-14 [--out FILE]
```
Captures a single frame of all gauge readings (raw + normalized + denormalized) and writes to stdout/file. Useful for recording reference points at known flight conditions ("at 250 KIAS, ground idle, these are all the gauge values").

#### Editing (standalone, file-based)

```
kiki-cli gauge set <CONTROL_ID> <NORMALIZED> <INDICATED>
```
Adds or updates a calibration point in the LUT file. For piecewise gauges, inserts the point at the correct position (sorted by normalized value), replacing any existing point within a configurable tolerance (default: 0.005 normalized). For linear gauges, recomputes scale/offset from all recorded points via least-squares fit.

Writes the updated file directly. If Core is running, the file watcher (when available) picks up the change automatically; otherwise use `gauge reload` to trigger a manual hot-reload.

```
kiki-cli gauge remove <CONTROL_ID> <NORMALIZED>
```
Removes the calibration point closest to the given normalized value (within tolerance). Writes the file directly; reload behavior same as `gauge set`.

#### Analysis (standalone, pure computation)

```
kiki-cli gauge inverse <CONTROL_ID> <INDICATED_VALUE>
```
Reverse lookup: given a real-world value, computes what normalized value maps to it. Useful for verification ("at 300 kts, what should the normalized reading be?").

For piecewise: inverse interpolation on the same point table.
For linear: `(indicated - offset) / scale`.

```
kiki-cli gauge export [--out FILE]
```
Dumps the LUT config from the resolved file to stdout or a file.

```
kiki-cli gauge diff <FILE>
```
Compares a LUT file against another LUT file (or the embedded default). Shows added/removed/changed points and the denormalization delta at each existing calibration point.

#### Reload (requires running Core)

```
kiki-cli gauge reload
```
Triggers a hot-reload of gauge LUTs in the running Core via a dev-tier Tauri command. Useful after editing the JSON file by hand when no file watcher is active.

#### Command Routing

All commands are standalone or file-based except `gauge reload`:

```
kiki-cli gauge listen ...     → standalone (direct UDP)
kiki-cli gauge watch ...      → standalone (direct UDP)
kiki-cli gauge discover ...   → standalone (direct UDP)
kiki-cli gauge snapshot ...   → standalone (direct UDP)
kiki-cli gauge set ...        → standalone (file write)
kiki-cli gauge remove ...     → standalone (file write)
kiki-cli gauge inverse ...    → standalone (pure computation on LUT)
kiki-cli gauge export         → standalone (reads LUT file)
kiki-cli gauge diff ...       → standalone (pure computation)
kiki-cli gauge reload         → requires running Core (dev-tier Tauri command)
```

#### Workflow Example

Calibrating the airspeed indicator for a new aircraft:

```bash
# 1. Start DCS, load into cockpit (Core does not need to be running).

# 2. Open a terminal and start watching the airspeed gauge (standalone UDP):
kiki-cli gauge watch PLT_AIRSPEED_NEEDLE
# Output: [12:34:56] PLT_AIRSPEED_NEEDLE  raw=0  norm=0.000  denorm=0 kts

# 3. In DCS, set airspeed to a known value (e.g., 200 kts by the gauge).
#    Read the normalized value from the watch output:
# Output: [12:35:10] PLT_AIRSPEED_NEEDLE  raw=16384  norm=0.250  denorm=??? kts

# 4. Record the calibration point (writes gauge-luts.json directly):
kiki-cli gauge set PLT_AIRSPEED_NEEDLE 0.250 200

# 5. Restart gauge watch to pick up the new LUT from file:
kiki-cli gauge watch PLT_AIRSPEED_NEEDLE
# Output: [12:35:10] PLT_AIRSPEED_NEEDLE  raw=16384  norm=0.250  denorm=200.0 kts

# 6. Repeat at different airspeeds until the curve is accurate.

# 7. Verify with inverse lookup:
kiki-cli gauge inverse PLT_AIRSPEED_NEEDLE 300
# Output: normalized: 0.440

# 8. Commit the updated gauge-luts.json when satisfied.
```

---

### Implementation Phases

### Phase 1 — Runtime-Loadable LUTs

**Scope:** `kiki-dcs` crate only. No CLI changes.

- Add `arc-swap` to workspace dependencies.
- Refactor `gauge_lut.rs`: `LazyLock` → `OnceLock<ArcSwap<GaugeLutStore>>`.
- Add `init(path)`, `reload(path)`, `current_config()` functions.
- Add `denormalize_with_details()` returning `GaugeReading`.
- Keep `include_str!()` as embedded fallback.
- Add `units` and `lut_type` metadata to the resolved store (already in JSON, just not surfaced).
- Update `IngestCoordinator` to call `gauge_lut::init()` at construction time.
- All existing tests must continue to pass (they exercise the embedded fallback path).
- Add new tests: file-based load, reload with validation errors, fallback to embedded.

### Phase 2 — CLI Tooling

**Scope:** `kiki-tools`, `kiki-dcs`.

- Add observation commands: `gauge listen`, `gauge watch`, `gauge discover`, `gauge snapshot`.
- Add editing commands: `gauge set`, `gauge remove`.
- Add analysis commands: `gauge inverse`, `gauge export`, `gauge diff`.
- Add `gauge reload` (dev-tier Tauri command integration).
- Wire `IngestCoordinator` to produce `GaugeReading` alongside `ControlValue` in the extraction pipeline.

### Phase 3 — Polish

- File watcher (`notify` crate) for automatic reload on LUT file save.
- `gauge capture` + `gauge fit` for curve-fitting workflow.
- Curve analysis: monotonicity warnings, coverage gap detection, max interpolation error report.

### Test Isolation

The `OnceLock<ArcSwap<GaugeLutStore>>` singleton is process-global. Tests that call
`init()` or `reload()` mutate this global, racing with reader tests that call
`denormalize()` or `has_lut()`. PR #190 serialized these with `serial_test` keyed
groups, but the race was serialized-around rather than eliminated.

Applying the same test-isolation philosophy as
[ADR-016](network-configuration-resolution.md) — extract a pure core and keep
the process-global as a thin wrapper — the pure computation logic was extracted from
the free functions into `GaugeLutStore` methods:

```rust
impl GaugeLutStore {
    pub(crate) fn from_paths(gauge_lut_dir: Option<&Path>, ...) -> Arc<Self>
    pub(crate) fn from_file(path: &Path) -> Result<Arc<Self>, GaugeLutError>
    pub(crate) fn has_lut(&self, control_id: &str) -> bool
    pub(crate) fn denormalize(&self, control_id: &str, normalized: f32) -> f32
    pub(crate) fn denormalize_with_details(&self, ...) -> Option<GaugeReading>
}
```

The public free functions (`gauge_lut::has_lut()`, `gauge_lut::denormalize()`, etc.)
remain unchanged as thin wrappers that read from the global store. Production callers
are unaffected. Tests construct local `GaugeLutStore` instances via `from_paths()` /
`from_file()` and call methods directly, bypassing the global singleton entirely.
This makes the race **unrepresentable**: no test modifies the global `LUTS` static.
The singleton remains the production API. The seam methods are `pub(crate)`, available
only within `kiki-dcs` for testing and internal use. External crates continue to call
the free function wrappers.

## Rationale

Runtime-loadable LUTs and standalone tooling shorten calibration while preserving a
lock-free extraction path and embedded fallback for ordinary operation.

## Rejected alternatives

### TUI-First Approach (ratatui)

Build a full terminal UI with real-time gauge table, interactive curve editor, and calibration workflow.

**Rejected because:** High implementation effort for a niche workflow. The CLI + JSON approach is more composable and covers the same use cases with less code. A TUI can be layered on top later if demand warrants it — 2026-04-04.

### Web UI Extension

Extend the Tauri desktop app or add a standalone web page for gauge calibration.

**Rejected because:** The desktop app targets end users, not developers doing aircraft calibration. Adding a calibration UI to the desktop app conflates audiences. A standalone web page requires serving static assets — more infrastructure than CLI commands for the same capability — 2026-04-04.

### RwLock Instead of ArcSwap

Use `RwLock<Arc<HashMap<...>>>` instead of `ArcSwap`.

**Not rejected outright** — this is a viable alternative. The read path would acquire a read lock on every `denormalize()` call (~30Hz × hundreds of controls). While `RwLock` read locks are cheap when uncontended, `ArcSwap` eliminates even that overhead. The difference is likely negligible in practice, but `ArcSwap` is the cleaner semantic fit for "read-mostly, write-rarely" data — 2026-04-04.

### Keep Compile-Time Embedding, Add Overlay File

Keep `include_str!()` as the primary LUT source but allow a runtime overlay file that patches individual entries.

**Rejected because:** This creates a confusing dual-source model where the effective LUT is a merge of embedded + overlay. Debugging "which value is this gauge actually using?" becomes harder. A single authoritative file with an embedded fallback is simpler to reason about — 2026-04-04.

## Consequences

### Positive

- **Calibration loop drops from minutes to sub-second.** Edit → reload → see result, no recompile.
- **Full observability of the extraction pipeline.** Raw, normalized, and denormalized values visible side-by-side for any gauge control.
- **Scriptable.** CLI + JSON output enables automated calibration workflows, regression testing, and CI validation.
- **No architectural disruption.** The extraction hot path remains lock-free (`ArcSwap` read). The fallback to embedded preserves backward compatibility.
- **Aircraft bring-up accelerated.** Standalone mode + discover command lets a developer identify and calibrate gauge controls without building out the full aircraft integration first.

### Negative / Risks

- **`arc-swap` dependency.** New crate dependency, though it is well-maintained and widely used. Alternative: `RwLock<Arc<...>>` with slightly more contention risk on the extraction hot path.
- **File-path resolution complexity.** Three-tier resolution (user override > repo-relative > embedded) adds configuration surface. Mitigated by clear logging on startup ("Loaded gauge LUTs from: ...").

### What This Does Not Address

- **GUI/TUI calibration UI.** A `ratatui`-based dashboard with visual curve editing would improve DX further but is out of scope for this proposal.
- **Multi-aircraft LUT management.** The file-path resolution supports per-aircraft files, but there is no UI for switching between aircraft LUT sets. The existing aircraft identity detection in Core handles this implicitly.
- **Automated curve fitting.** Phase 3 mentions `gauge fit` but does not detail the algorithm. A separate design note should cover the fitting approach (least-squares piecewise linear, knot selection, error metrics).

### Known Limitations

- **Remote/relay gauge observation.** In the relay deployment scenario (Core on
  macOS, DCS on Windows), standalone gauge CLI commands must run on the Windows
  machine where DCS-BIOS UDP multicast is available. There is no remote gauge
  streaming path in this architecture. If remote gauge observation is needed, it
  will require a future extension (e.g., gauge data forwarding through the relay
  transport or a polling endpoint).

## Related

- [gauge LUT implementation](../../crates/kiki-dcs/src/dcs_bios/gauge_lut.rs)
- [gauge LUT data](../../contracts/aircraft/f-14/gauge-luts.json)
- [extraction pipeline](../../crates/kiki-dcs/src/dcs_bios/generic_extract.rs)
- [ingest coordinator](../../crates/kiki-dcs/src/ingest.rs)
- [CLI entry point](../../crates/kiki-tools/src/cli/main.rs)
- [DCS-BIOS UDP listener](../../crates/kiki-dcs/src/dcs_bios/udp.rs)
- [ADR-008](dcs-source-selection.md)
- [ADR-009](aircraft-data-architecture.md)
