commit 212d780c8d8f3968111557f1fd319a6bb15a0e28
Author: Gwang Yoon Hwang <ryumiel@gmail.com>
Date:   Fri Apr 3 21:38:39 2026

    docs: add desktop UI reorganization roadmap and ADR-015 gauge tuning
    
    Add two new specification documents:
    
    - Desktop UI and API surface reorganization roadmap item covering
      pilot-workflow modes, domain-scoped events, and store split
    - ADR-015 proposing gauge denormalization tuning infrastructure with
      hot-reload LUTs and CLI calibration tooling

diff --git a/docs/adr/adr-015-gauge-denormalization-tuning.md b/docs/adr/adr-015-gauge-denormalization-tuning.md
new file mode 100644
index 0000000..e72bc98
--- /dev/null
+++ b/docs/adr/adr-015-gauge-denormalization-tuning.md
@@ -0,0 +1,423 @@
+# ADR-015: Gauge Denormalization Tuning Infrastructure
+
+## Status
+Proposed
+
+## Context
+
+Gauge denormalization converts DCS-BIOS normalized values (0.0–1.0) to real-world units (kts, psi, degC) via per-aircraft lookup tables. Today this system has three structural problems that make calibration painful:
+
+1. **Compile-time embedding** — `gauge_lut.rs` uses `include_str!()` to bake `gauge-luts.json` into the binary at build time, stored in a `LazyLock`. Any LUT change requires a full `cargo build` + restart cycle.
+
+2. **No raw/normalized visibility** — `extract_integer()` in `generic_extract.rs` computes the normalized value internally but only emits the denormalized `ControlValue::Float`. The raw u16 and normalized f32 are discarded. There is no way to see what DCS-BIOS actually sent vs. what the gauge displays.
+
+3. **No tooling** — Calibration is entirely manual: fly in DCS, eyeball a gauge reading, edit JSON by hand, recompile, restart, repeat. There is no CLI command, API endpoint, or interactive tool for inspecting or tuning gauge mappings.
+
+The F-14B currently has 11 gauge LUTs (4 piecewise, 7 linear). As aircraft support expands, the calibration problem scales — each new aircraft needs its own set of LUTs, hand-fitted from cockpit observation.
+
+### Goals
+
+- Eliminate the recompile loop: editing a LUT should take effect within one DCS-BIOS frame cycle (~33ms).
+- Make raw, normalized, and denormalized values simultaneously visible for any gauge control.
+- Provide CLI tooling for inspecting, watching, and editing gauge mappings against live DCS data.
+- Support a standalone workflow that works without the full Core runtime (for initial aircraft bring-up).
+
+## Decision
+
+Implement gauge tuning infrastructure in two complementary tracks:
+
+### Track A — Hot-Reload Runtime + CLI Commands
+
+Modify the Core runtime to load gauge LUTs from the filesystem at startup and support hot-reload. Add CLI subcommands and an API endpoint for gauge inspection and tuning.
+
+### Track B — Standalone Calibration Tool
+
+Add a standalone `gauge` subcommand to `kiki-cli` that listens to DCS-BIOS UDP multicast directly, loads gauge LUTs from file, and provides an interactive calibration workflow without requiring a running Core.
+
+Both tracks share a common foundation (the runtime LUT changes in `kiki-dcs`), diverging only in how the calibration interface is delivered.
+
+---
+
+## Detailed Design
+
+### Shared Foundation: Runtime-Loadable Gauge LUTs
+
+**Current state:** `gauge_lut.rs` uses `static GAUGE_LUTS: LazyLock<HashMap<String, ResolvedGauge>>` initialized from `include_str!()`.
+
+**Change:** Replace with a runtime-loadable, hot-swappable LUT store.
+
+```
+gauge_lut.rs (current)                    gauge_lut.rs (proposed)
+─────────────────────────                 ─────────────────────────
+const JSON: &str = include_str!(...);     // No include_str!
+static LUTS: LazyLock<HashMap<...>>;      static LUTS: OnceLock<ArcSwap<GaugeLutStore>>;
+                                          
+fn denormalize(id, norm) -> f32           fn denormalize(id, norm) -> f32
+  // reads LazyLock                         // reads ArcSwap::load()
+
+                                          fn denormalize_with_details(id, raw, max) -> GaugeReading
+                                            // returns {raw, normalized, denormalized, units}
+
+                                          fn reload(path) -> Result<(), Error>
+                                            // parse file, validate, ArcSwap::store()
+
+                                          fn current_config() -> Arc<GaugeLutStore>
+                                            // snapshot for inspection
+```
+
+**Key design choices:**
+
+1. **`ArcSwap` over `RwLock`** — The hot path (30Hz extraction for hundreds of controls) must remain lock-free. `ArcSwap` gives atomic pointer swap on reload with zero contention on the read path. The `arc-swap` crate is well-established and adds minimal overhead.
+
+2. **`OnceLock` for initialization** — The LUT store must be initialized exactly once at startup with a file path. `OnceLock` enforces this. `reload()` can be called afterward to swap the contents.
+
+3. **Fallback to embedded** — Keep `include_str!()` as a compile-time fallback. If no runtime LUT file is found at the expected path, fall back to the embedded version. This preserves the zero-config startup guarantee and prevents regressions for users who don't use the tuning workflow.
+
+4. **Validation on reload** — The same validation rules (monotonic x-values, minimum 2 points) run on every reload. A malformed file is rejected with an error log; the previous good LUT remains active. No silent corruption.
+
+**New type: `GaugeReading`**
+
+```rust
+/// Complete extraction result for a single gauge control.
+pub struct GaugeReading {
+    pub control_id: String,
+    pub raw: u16,
+    pub normalized: f32,
+    pub denormalized: f32,
+    pub units: String,        // "kts", "psi", "degC", "pct", etc.
+    pub lut_type: LutType,    // Linear | Piecewise
+}
+
+pub enum LutType {
+    Linear { scale: f32, offset: f32 },
+    Piecewise { point_count: usize },
+}
+```
+
+This is the shared data structure that both Track A and Track B expose to their respective interfaces.
+
+**File path resolution:**
+
+The runtime LUT file path follows the existing per-aircraft contract pattern:
+```
+contracts/aircraft/{aircraft}/gauge-luts.json    (repo-relative, for dev)
+~/.kiki/aircraft/{aircraft}/gauge-luts.json      (user override, for runtime tuning)
+```
+
+Resolution order: user override > repo-relative > embedded fallback.
+
+---
+
+### Track A: Hot-Reload Runtime + CLI Commands
+
+#### A.1 — API Endpoint
+
+Add a gauge inspection endpoint to the Core HTTP server (`kiki-api`):
+
+```
+GET /v1/gauges
+```
+
+Returns all gauge controls with their current live readings:
+
+```json
+{
+  "aircraft": "F-14B",
+  "source": "file",          // "file" | "embedded" | "user-override"
+  "gauges": {
+    "PLT_AIRSPEED_NEEDLE": {
+      "raw": 26800,
+      "normalized": 0.409,
+      "denormalized": 287.3,
+      "units": "kts",
+      "type": "piecewise",
+      "points": [[0.0, 0], [0.055, 60], ...]
+    },
+    "PLT_ENGINE_RPM_L": {
+      "raw": 32768,
+      "normalized": 0.500,
+      "denormalized": 55.0,
+      "units": "pct",
+      "type": "linear",
+      "scale": 110.0,
+      "offset": 0.0
+    }
+  }
+}
+```
+
+This endpoint reads both the current LUT configuration and the live parser memory in a single snapshot, producing `GaugeReading` for every configured gauge.
+
+```
+POST /v1/gauges/reload
+```
+
+Triggers a LUT reload from the filesystem. Returns success/error with validation details. This is the programmatic counterpart to file-watching.
+
+```
+GET /v1/gauges/stream
+```
+
+SSE endpoint streaming gauge readings at 4Hz (250ms, matching existing telemetry coalescing). Supports `?ids=PLT_AIRSPEED_NEEDLE,PLT_ENGINE_RPM_L` filter parameter to reduce noise.
+
+#### A.2 — CLI Subcommands
+
+New `gauge` subcommand group in `kiki-cli`:
+
+```
+kiki-cli gauge list [--json]
+```
+Lists all configured gauges with their type, units, and current config summary. Hits `GET /v1/gauges`.
+
+```
+kiki-cli gauge watch <CONTROL_ID|--all> [--json]
+```
+Streams live gauge readings to stdout. Uses `GET /v1/gauges/stream`.
+
+Human-readable output:
+```
+[12:34:56] PLT_AIRSPEED_NEEDLE  raw=26800  norm=0.409  denorm=287.3 kts
+[12:34:56] PLT_AIRSPEED_NEEDLE  raw=27100  norm=0.413  denorm=291.0 kts
+[12:34:57] PLT_AIRSPEED_NEEDLE  raw=27400  norm=0.418  denorm=294.7 kts
+```
+
+JSON output (`--json`): one JSON object per line for piping to `jq` or other tools.
+
+```
+kiki-cli gauge set <CONTROL_ID> <NORMALIZED> <INDICATED>
+```
+Adds or updates a calibration point in the LUT file. For piecewise gauges, inserts the point at the correct position (sorted by normalized value), replacing any existing point within a configurable tolerance (default: 0.005 normalized). For linear gauges, recomputes scale/offset from all recorded points via least-squares fit.
+
+Writes the updated file and triggers a hot-reload via `POST /v1/gauges/reload`.
+
+```
+kiki-cli gauge remove <CONTROL_ID> <NORMALIZED>
+```
+Removes the calibration point closest to the given normalized value (within tolerance). Writes and reloads.
+
+```
+kiki-cli gauge inverse <CONTROL_ID> <INDICATED_VALUE>
+```
+Reverse lookup: given a real-world value, computes what normalized value maps to it. Useful for verification ("at 300 kts, what should the normalized reading be?").
+
+For piecewise: inverse interpolation on the same point table.
+For linear: `(indicated - offset) / scale`.
+
+```
+kiki-cli gauge reload
+```
+Triggers `POST /v1/gauges/reload` manually. Useful after editing the JSON file by hand.
+
+```
+kiki-cli gauge export [--out FILE]
+```
+Dumps the currently active LUT config to stdout or a file. This exports whatever the runtime is using, including any hot-reloaded changes.
+
+```
+kiki-cli gauge diff <FILE>
+```
+Compares a LUT file against the currently active config. Shows added/removed/changed points and the denormalization delta at each existing calibration point.
+
+#### A.3 — Workflow Example
+
+Calibrating the airspeed indicator for a new aircraft:
+
+```bash
+# 1. Start DCS, load into cockpit. Start kiki.
+
+# 2. Open a terminal and start watching the airspeed gauge:
+kiki-cli gauge watch PLT_AIRSPEED_NEEDLE
+# Output: [12:34:56] PLT_AIRSPEED_NEEDLE  raw=0  norm=0.000  denorm=0 kts
+
+# 3. In DCS, set airspeed to a known value (e.g., 200 kts by the gauge).
+#    Read the normalized value from the watch output:
+# Output: [12:35:10] PLT_AIRSPEED_NEEDLE  raw=16384  norm=0.250  denorm=??? kts
+
+# 4. Record the calibration point:
+kiki-cli gauge set PLT_AIRSPEED_NEEDLE 0.250 200
+
+# 5. The watch terminal immediately shows the updated denormalization:
+# Output: [12:35:10] PLT_AIRSPEED_NEEDLE  raw=16384  norm=0.250  denorm=200.0 kts
+
+# 6. Repeat at different airspeeds until the curve is accurate.
+
+# 7. Verify with inverse lookup:
+kiki-cli gauge inverse PLT_AIRSPEED_NEEDLE 300
+# Output: normalized: 0.440
+
+# 8. Commit the updated gauge-luts.json when satisfied.
+```
+
+---
+
+### Track B: Standalone Calibration Tool
+
+#### B.1 — Motivation
+
+Track A requires a running Core. Track B provides a lightweight alternative for scenarios where Core isn't available or desired:
+
+- **Initial aircraft bring-up** — When adding a new aircraft, the developer may not have all the infrastructure wired up yet. They need to observe raw DCS-BIOS values and build a LUT from scratch.
+- **Isolated testing** — A standalone tool can run on a machine that only has DCS + DCS-BIOS installed, without kiki's full runtime.
+- **Rapid iteration** — No Core startup time, no WebSocket/IPC complexity. Just UDP multicast → display.
+
+#### B.2 — Design
+
+Add a `gauge` subcommand group to `kiki-cli` under the standalone (no-Core-required) section:
+
+```
+kiki-cli gauge listen [--aircraft F-14B] [--ids <CONTROL_ID,...>] [--json]
+```
+Standalone mode: listens directly to DCS-BIOS UDP multicast (239.255.50.10:5010), loads DCS-BIOS JSON definitions from `third_party/dcs-bios/`, loads gauge LUTs from `contracts/aircraft/{aircraft}/gauge-luts.json`, and streams live `GaugeReading` to stdout.
+
+Does **not** require a running Core. Uses the existing `UdpListener` from `kiki-dcs::dcs_bios::udp` and `IngestCoordinator` from `kiki-dcs::ingest`.
+
+```
+kiki-cli gauge listen --aircraft F-14B --ids PLT_AIRSPEED_NEEDLE
+```
+Output:
+```
+Listening on 239.255.50.10:5010 (standalone, no Core required)
+Aircraft: F-14B (267 controls loaded, 11 gauge LUTs)
+
+[12:34:56.100] PLT_AIRSPEED_NEEDLE  raw=26800  norm=0.409  denorm=287.3 kts
+[12:34:56.350] PLT_AIRSPEED_NEEDLE  raw=26850  norm=0.410  denorm=287.9 kts
+...
+```
+
+```
+kiki-cli gauge discover --aircraft F-14B [--threshold 1]
+```
+Discovery mode for initial aircraft bring-up. Listens to DCS-BIOS and shows **all integer controls** that have `max_value > 1` and are actively changing, with their raw and normalized values. This helps identify which controls are gauge needles that need LUTs.
+
+The `--threshold` flag filters to controls whose normalized value has changed by at least N% since the last display, reducing noise from jittery controls.
+
+```
+kiki-cli gauge snapshot --aircraft F-14B [--out FILE]
+```
+Captures a single frame of all gauge readings (raw + normalized + denormalized) and writes to stdout/file. Useful for recording reference points at known flight conditions ("at 250 KIAS, ground idle, these are all the gauge values").
+
+#### B.3 — Shared Command Routing
+
+The `gauge` subcommand group contains both standalone and Core-dependent commands. Routing logic:
+
+```
+kiki-cli gauge listen ...     → standalone (direct UDP)
+kiki-cli gauge discover ...   → standalone (direct UDP)
+kiki-cli gauge snapshot ...   → standalone (direct UDP)
+kiki-cli gauge list ...       → Core-dependent (HTTP API)
+kiki-cli gauge watch ...      → Core-dependent (HTTP API)
+kiki-cli gauge set ...        → standalone (file write) + optional Core reload
+kiki-cli gauge remove ...     → standalone (file write) + optional Core reload
+kiki-cli gauge inverse ...    → standalone (pure computation on LUT)
+kiki-cli gauge reload         → Core-dependent (HTTP API)
+kiki-cli gauge export         → standalone or Core-dependent (flag-switched)
+kiki-cli gauge diff ...       → standalone (pure computation)
+```
+
+Commands marked "standalone" work without a running Core. `gauge set` and `gauge remove` write the LUT file directly and optionally call `POST /v1/gauges/reload` if Core is reachable (best-effort, no error if Core is down).
+
+---
+
+## Implementation Phases
+
+### Phase 1 — Runtime-Loadable LUTs (Shared Foundation)
+
+**Scope:** `kiki-dcs` crate only. No API or CLI changes.
+
+- Add `arc-swap` to workspace dependencies.
+- Refactor `gauge_lut.rs`: `LazyLock` → `OnceLock<ArcSwap<GaugeLutStore>>`.
+- Add `init(path)`, `reload(path)`, `current_config()` functions.
+- Add `denormalize_with_details()` returning `GaugeReading`.
+- Keep `include_str!()` as embedded fallback.
+- Add `units` and `lut_type` metadata to the resolved store (already in JSON, just not surfaced).
+- Update `IngestCoordinator` to call `gauge_lut::init()` at construction time.
+- All existing tests must continue to pass (they exercise the embedded fallback path).
+- Add new tests: file-based load, reload with validation errors, fallback to embedded.
+
+### Phase 2 — Core API + CLI Watch (Track A)
+
+**Scope:** `kiki-api`, `kiki-runtime`, `kiki-tools`.
+
+- Add `GET /v1/gauges` endpoint to `kiki-api` server.
+- Add `POST /v1/gauges/reload` endpoint.
+- Add `GET /v1/gauges/stream` SSE endpoint (reuse `StreamBroadcaster` pattern).
+- Wire `IngestCoordinator` to produce `GaugeReading` alongside `ControlValue` in the extraction pipeline.
+- Add `kiki-cli gauge list` and `kiki-cli gauge watch` commands.
+- Add `kiki-cli gauge reload` command.
+
+### Phase 3 — CLI Editing + Standalone Listen (Track A + B)
+
+**Scope:** `kiki-tools`, `kiki-dcs`.
+
+- Add `kiki-cli gauge set`, `gauge remove`, `gauge inverse`, `gauge export`, `gauge diff`.
+- Add `kiki-cli gauge listen` (standalone mode using `UdpListener` + `IngestCoordinator`).
+- Add `kiki-cli gauge discover` for new aircraft bring-up.
+- Add `kiki-cli gauge snapshot`.
+
+### Phase 4 — Polish (Optional)
+
+- File watcher (`notify` crate) for automatic reload on LUT file save.
+- `gauge capture` + `gauge fit` for curve-fitting workflow.
+- Curve analysis: monotonicity warnings, coverage gap detection, max interpolation error report.
+
+---
+
+## Consequences
+
+### Positive
+
+- **Calibration loop drops from minutes to sub-second.** Edit → reload → see result, no recompile.
+- **Full observability of the extraction pipeline.** Raw, normalized, and denormalized values visible side-by-side for any gauge control.
+- **Scriptable.** CLI + JSON output enables automated calibration workflows, regression testing, and CI validation.
+- **No architectural disruption.** The extraction hot path remains lock-free (`ArcSwap` read). The API surface is additive. The fallback to embedded preserves backward compatibility.
+- **Aircraft bring-up accelerated.** Standalone mode + discover command lets a developer identify and calibrate gauge controls without building out the full aircraft integration first.
+
+### Negative / Risks
+
+- **`arc-swap` dependency.** New crate dependency, though it is well-maintained and widely used. Alternative: `RwLock<Arc<...>>` with slightly more contention risk on the extraction hot path.
+- **File-path resolution complexity.** Three-tier resolution (user override > repo-relative > embedded) adds configuration surface. Mitigated by clear logging on startup ("Loaded gauge LUTs from: ...").
+- **Dual-mode CLI.** The `gauge` subcommand mixing standalone and Core-dependent commands may confuse users. Mitigated by clear error messages ("Core not running — this command requires a running Core. Use `gauge listen` for standalone mode.").
+
+### What This Does Not Address
+
+- **GUI/TUI calibration UI.** A `ratatui`-based dashboard with visual curve editing would improve DX further but is out of scope for this proposal. The API endpoints designed here would serve as the backend for such a UI.
+- **Multi-aircraft LUT management.** The file-path resolution supports per-aircraft files, but there is no UI for switching between aircraft LUT sets. The existing aircraft identity detection in Core handles this implicitly.
+- **Automated curve fitting.** Phase 4 mentions `gauge fit` but does not detail the algorithm. A separate design note should cover the fitting approach (least-squares piecewise linear, knot selection, error metrics).
+
+## Alternatives Considered
+
+### TUI-First Approach (ratatui)
+
+Build a full terminal UI with real-time gauge table, interactive curve editor, and calibration workflow.
+
+**Rejected because:** High implementation effort for a niche workflow. The CLI + JSON approach is more composable and covers the same use cases with less code. A TUI can be layered on top of the API endpoints later if demand warrants it.
+
+### Web UI Extension
+
+Extend the Tauri desktop app or add a standalone web page for gauge calibration.
+
+**Rejected because:** The desktop app targets end users, not developers doing aircraft calibration. Adding a calibration UI to the desktop app conflates audiences. A standalone web page is viable but requires serving static assets — more infrastructure than CLI commands for the same capability.
+
+### RwLock Instead of ArcSwap
+
+Use `RwLock<Arc<HashMap<...>>>` instead of `ArcSwap`.
+
+**Not rejected outright** — this is a viable alternative. The read path would acquire a read lock on every `denormalize()` call (~30Hz × hundreds of controls). While `RwLock` read locks are cheap when uncontended, `ArcSwap` eliminates even that overhead. The difference is likely negligible in practice, but `ArcSwap` is the cleaner semantic fit for "read-mostly, write-rarely" data.
+
+### Keep Compile-Time Embedding, Add Overlay File
+
+Keep `include_str!()` as the primary LUT source but allow a runtime overlay file that patches individual entries.
+
+**Rejected because:** This creates a confusing dual-source model where the effective LUT is a merge of embedded + overlay. Debugging "which value is this gauge actually using?" becomes harder. A single authoritative file with an embedded fallback is simpler to reason about.
+
+## Related Docs
+
+- Gauge LUT implementation: `crates/kiki-dcs/src/dcs_bios/gauge_lut.rs`
+- Gauge LUT data: `contracts/aircraft/f-14/gauge-luts.json`
+- Extraction pipeline: `crates/kiki-dcs/src/dcs_bios/generic_extract.rs`
+- Ingest coordinator: `crates/kiki-dcs/src/ingest.rs`
+- CLI entry point: `crates/kiki-tools/src/cli/main.rs`
+- DCS-BIOS UDP listener: `crates/kiki-dcs/src/dcs_bios/udp.rs`
+- HTTP server: `crates/kiki-api/src/server.rs`
+- Source selection policy: [ADR-008](adr-008-dcs-source-selection.md)
+- Aircraft data architecture: [ADR-009](adr-009-aircraft-data-architecture.md)
