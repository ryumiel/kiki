# Kiki Project Maturity Profile

> **Status:** Seventh assessment
> **Date:** 2026-04-03
> **Commit:** `be1bc49` (fix(runtime): add per-source stale threshold to stop VAICOM status oscillation (#65))
> **Prior baseline:** `494f8c6` (2026-03-27) — [diff: 16 commits](#commits-since-baseline)
> **Method:** Full zero-base refresh of all 13 perspectives using parallel analysis agents against the current repository state, grounded in source code, documentation, workflows, configuration, and git-history evidence. This pass incorporated the API-WorldModel decoupling (3 refactor commits), generic DCS-BIOS loader (#56), marker-based patcher append management (#57), VAICOM Lua internalization (#64), DCS hook chaining and multicast fixes (#60), DCS-BIOS path resolution (#59), and per-source stale thresholds (#65). Ratings use simple unweighted average for the composite. See [Rating Scale](#rating-scale) for anchor definitions and the Confidence column for evidence basis.
> **Scope:** Full repository — 10 Rust crates, Tauri desktop app, Rio (rio/), VR overlay, contracts, CI, docs
> **Caveat:** Quantitative claims (line counts, test counts) reflect the codebase at the commit above and decay with each subsequent commit. Re-run to refresh.
> **Refreshed:** 2026-09-11 — the documentation-governance statements changed by the documentation-standard update (Roles & Responsibilities bullets, the `contracts/README.md` gap) were updated in place; scores and all other figures are still the 2026-04-03 snapshot.

---

## Executive Summary

| Tier | Perspective | Rating | Δ | Confidence | Verdict |
|------|------------|--------|---|------------|---------|
| **1. Design Quality** | Architecture | 4.4 / 5 | **+0.3** | HIGH | API-WorldModel coupling fully resolved (0 production kiki-dcs imports); F14Telemetry eliminated; BiosMemorySource trait injection; dependency DAG cleaner than ever |
| | Expandability | 3.8 / 5 | **+0.6** | HIGH | Both prior active constraints resolved: generic DCS-BIOS loader replaces F14Telemetry, IngestCoordinator parameterized by aircraft_id; all major extension points data-driven; constrained by hardcoded "F-14B" in CoreRuntime and untested beyond F-14B |
| **2. Verification & Delivery** | Testability | 4.2 / 5 | — | HIGH | 1,819 Rust tests, 1,121 TS unit assertions + 125 E2E; 50 new patcher/loader tests offset TS fixture removal; headless still zero, E2E still advisory |
| | CI/CD & Release | 2.8 / 5 | — | HIGH | Validation CI unchanged (6 merge-blocking jobs); release automation still completely absent — zero CD |
| **3. Runtime Operations** | Resilience | 3.6 / 5 | +0.1 | MEDIUM | Hook chaining, multicast-on-all-interfaces, and JSON path cascade fix 3 real failure modes; per-source stale thresholds stop VAICOM oscillation; flat supervision and VAICOM permanent-death still systemic |
| | Observability | 3.9 / 5 | — | HIGH | No change; log crate only, /health still omits speech/audio, 42 ad-hoc console.error/warn in desktop |
| **4. Real-time & Performance** | Performance & Latency | 3.4 / 5 | — | MEDIUM | Lock-free audio pipeline intact; generic DCS-BIOS loader is runtime-loaded JSON but same asymptotic extraction cost; VR full_render() still untimed |
| | Real-time Budget Compliance | 3.0 / 5 | — | MEDIUM | 1 of 5 paths instrumented (speech finalization); 4 remain uninstrumented |
| **5. Security** | Security | 4.1 / 5 | +0.1 | HIGH | Marker-based SHA-256 integrity verification; VAICOM Lua internalization shifts supply-chain risk model (update-time → shipping-time); main WS role enforcement and VAICOM 0.0.0.0 binding still open |
| **6. Domain & Safety** | Voice Accuracy & Safety | 2.6 / 5 | — | MEDIUM | 247 intents; confidence score captured but NEVER gated; 71 single-word phrases across 47 intents trigger irreversible actions with no undo; zero safety improvements in 16 commits |
| **7. Governance** | Traceability | 4.8 / 5 | +0.1 | HIGH | Highest-risk tech debt (api-worldmodel-coupling) retired; 11 active items tracked; 1,023 commits at 100% conventional compliance |
| | Roles & Responsibilities | 4.2 / 5 | — | HIGH | 9/10 crates documented; kiki-dcs entry docs still missing; contracts/README.md added 2026-09-11 as the contract tier registry |
| **8. Experience** | Usability | 4.0 / 5 | — | HIGH | Per-source stale thresholds stabilize VAICOM status pill; broken clone URL, three-terminal startup, and no VR passive degradation all unchanged |

**Composite: 3.8 / 5** (unweighted average of 13 perspectives, up from 3.7; driven by Architecture +0.3 and Expandability +0.6 from API-WorldModel decoupling and generic DCS-BIOS loader)
- Median: 3.9 | Floor: 2.6 (Voice Safety)
- Score distribution: 11 of 13 perspectives >= 3.0; 2 below (Voice Safety 2.6, CI/CD 2.8) — unchanged
- Critical-risk perspectives: **Voice Safety (2.6 — confidence never gated, irreversible single-word commands)**, CI/CD (2.8 — zero release automation), RT Budget (3.0 — 4/5 paths uninstrumented)
- Largest single movements: **Expandability +0.6** (both active constraints resolved; constrained by untested multi-aircraft); **Architecture +0.3** (highest-risk tech debt eliminated)
- **Strategy observation:** All 5 prior "Immediate" priority actions remain unaddressed; 2 of 4 "major rework" items completed. The team chose to prioritize architectural improvement over operational safety and delivery maturity. This is a **deliberate choice, not a constraint** — the 5 "Immediate" items (confidence gating, /health 503, WS role enforcement, speech/audio in /health, clone URL) are estimated at <10 hours total effort combined. Voice Safety has now been at or below 3.0 for two consecutive assessments with zero remediation.

---

## Tier 1: Design Quality

### Architecture (4.4 / 5)

**Strengths:**
- Compile-enforced crate layering: `kiki-core` has zero workspace dependencies (verified by Cargo.toml grep). The invariant "core never depends on runtime" is documented in 3 places and enforced by the dependency graph. Zero invariant violations found in zero-base analysis.
- Clean unidirectional dependency DAG across 10 crates: Leaves (core) → Domain (dcs, speech) → API → Runtime → Entry Points (desktop, headless), acyclic, with `cfg(windows)` gating for VR.
- Contract-first design with 28 JSON schemas plus 41 data definition files in `contracts/`, runtime schema validation on both sides, and generated outputs for Rust plus both TypeScript consumers (`rio/` and `desktop/`). Codegen drift detection spans all three targets.
- Two-lane model (Local Lane deterministic/offline vs AI Lane cloud/best-effort) cleanly separates safety-critical and best-effort paths. No cross-lane type coupling; `kiki-core` does not import Rio types; speech/orchestrator.rs owns the fallback decision boundary.
- Dedicated audio WebSocket on :7202 ([ADR-013](adr/core-rio-audio-transport.md)) separates binary PCM frames from tool-execution JSON, eliminating head-of-line blocking. Single-connection atomic guard, `rio_audio` role enforcement, and handshake-based port discovery.
- Transactional dcs-patcher with install-scoped patcher state, atomic persistence, `Preparing`/`Committed` transaction phases, pure patch planning, and privilege minimization.
- SHM protocol v4 ([ADR-014](adr/vr-overlay-shared-memory-protocol.md)) replaces v3 triple-buffer with four-slot coherent-frame protocol supporting multiple simultaneous VR consumers.
- Instrument panel extraction with `F14InstrumentPanel` and `InstrumentPanel` tagged enum providing proper source separation between Lua engineering truth and DCS-BIOS cockpit instrument readings. Data-driven gauge denormalization via `contracts/aircraft/f-14/gauge-luts.json`.
- `Indicated<T>` zero-cost newtype enforcing compiler-level separation between instrument indications and engineering-truth values.
- `kiki-runtime` re-exports runtime-facing types, allowing `kiki-desktop` to depend on `kiki-runtime` instead of pulling core/speech/api/dcs directly.
- 8 major shared dependency groups centralized in `[workspace.dependencies]`.
- Structured logging infrastructure across both Rust and TypeScript with proper timestamps, levels, and module context ([ADR-010](adr/workspace-logging-convention.md)).
- **NEW: API-WorldModel decoupling complete** — `kiki-api` production dependency on `kiki-dcs` removed (moved to `[dev-dependencies]` for test fixtures only). Zero `use kiki_dcs` imports in production code across all of `crates/kiki-api/src/`. Domain types (`VaicomSnapshot`, `CommsRecipient`, `TransmissionEvent`, `BiosMemorySource` trait, `MissionContext`, `PlayerInfo`, `CommsRadio`, `ChannelPreset`) now live in `kiki-core/src/comms/types.rs` (116 lines). WorldModel accepts domain types, not protocol types. Architecture docs updated (`docs/arch/overview.md:31` shows kiki-api → kiki-core only).
- **NEW: Generic DCS-BIOS loader** — `json_loader.rs` (314 lines) reads DCS-BIOS native JSON files at runtime; `generic_extract.rs` (300 lines) extracts `ControlValue` (Bool/Integer/Float/Str) from memory with gauge LUT denormalization at extraction time. Replaces 18,500+ lines of hand-maintained F14-specific catalog code.
- **NEW: ContextSnapshotV2** — `bios: HashMap<String, ControlValue>` + `lua: LuaSnapshot` + `derived: DerivedState` replaces 7 domain-specific section structs, enabling aircraft-agnostic telemetry flow.

**Key Risks:**
- ~~**API-WorldModel coupling** (highest-risk tech debt)~~ — **RESOLVED.** Tech debt item deleted. `kiki-api` depends only on `kiki-core` in production.
- ~~**F14Telemetry hard lock**~~ — **RESOLVED.** Zero references to `F14Telemetry` remain in the codebase. Generic loader is aircraft-agnostic.
- **Hardcoded aircraft name**: `CoreRuntime::new()` still hardcodes `"F-14B"` as the aircraft name passed to `IngestCoordinator::for_aircraft`. Tracked in `docs/tech-debt/hardcoded-aircraft-and-json-path.md` (JSON path half resolved, aircraft name still open).

### Expandability (3.8 / 5)

**What's data-driven (ready for extension):**
- Intent catalog — filesystem-scanned `contracts/intents/`, zero code changes to add new intents
- Aircraft definition schema — `contracts/aircraft/{id}/` with validated JSON; `AircraftDefinition::load(id)` with case-insensitive matching
- Gauge lookup tables — `contracts/aircraft/f-14/gauge-luts.json` with piecewise-linear interpolation; new aircraft gauges only require data files
- InstrumentPanel tagged enum — `F14InstrumentPanel` variant alongside the enum; new aircraft variants plug in at the enum level
- Speech backend trait — `RecognizerBackend` with 5 async methods
- VR DND phases — `Vec<String>` configurable via JSON
- xAI tool catalog — schema-driven from Rio responses, no hardcoding in Core
- System prompt — delegated to Rio; Core provides validation context only
- **NEW: Generic DCS-BIOS telemetry** — `json_loader.rs` reads any DCS-BIOS module's JSON at runtime; `IngestCoordinator::for_aircraft(aircraft_id, json_dir)` is parameterized — adding a new aircraft requires only data files
- **NEW: BiosMemorySource trait** — `kiki-api` depends on trait, not concrete parser; new memory sources (replay, mock, multi-aircraft) inject at runtime boundary
- **NEW: Domain types in kiki-core** — `VaicomSnapshot`, `CommsRecipient`, `TransmissionEvent` abstract over protocol-level details; new DCS adapters implement the same boundary
- **NEW: Marker-based patcher append management** — `KIKI:PATCH:BEGIN/END` markers with SHA-256 integrity; dual-read dispatch supports both marker and legacy formats; new managed appends require only block ID and content
- **NEW: VAICOM Lua compile-time embedding** — `vaicom_lua!` macro embeds 8 Lua scripts at compile time; `--vaicom-source` override for dev iteration

**What's hardcoded (blocks multi-aircraft/multi-provider):**

| Component | Coupling | Status | Effort to Generalize |
|-----------|----------|--------|---------------------|
| ~~DCS-BIOS telemetry~~ | ~~`F14Telemetry` with 40+ hardcoded control IDs~~ | **RESOLVED** — generic json_loader | Done |
| ~~Ingest coordinator~~ | ~~Directly coupled to `F14Telemetry`~~ | **RESOLVED** — parameterized by aircraft_id | Done |
| Aircraft name in runtime | `CoreRuntime::new()` hardcodes `"F-14B"` | Active constraint | Small — detect from mission/config |
| AI voice provider | `XaiRealtimeClient` concrete class | Config-abstracted (string keys only in Core) | Medium rework |
| Rule engine | Self-contained, no aircraft-specific hardcoding | Encapsulated | Medium rework for extensibility |

7 of 9 original coupling points have been resolved or encapsulated. The 2 remaining active constraints (hardcoded aircraft name, AI voice provider) require smaller rework than the prior F14Telemetry/API-WorldModel items.

**Critic-corrected assessment:** The generic loader is architecturally extensible and the two hardest coupling points are genuinely resolved. However, three factors constrain the score below 4.0: (1) `CoreRuntime::new()` hardcodes `"F-14B"` — no runtime config mechanism exists to select an alternate aircraft, (2) the generic loader has only been validated against F-14B — no actual multi-aircraft deployment (F/A-18C, F-16C) has been tested, and (3) the rating scale defines 4.0 as "exceeds typical expectations," which requires evidence beyond architectural readiness. The revised 3.8 credits the real architectural progress while acknowledging the gap between "ready" and "proven."

---

## Tier 2: Verification & Delivery

### Testability (4.2 / 5)

**Coverage:**
- 1,819 Rust `#[test]` / `#[tokio::test]` functions (1,727 + 92) across workspace crates and test modules (+12 from prior baseline)
- 1,121 TypeScript unit test assertions (`expect()` calls) across `rio/` (713) and `desktop/` (408), plus 125 E2E assertions in Playwright specs
- Desktop TS assertions declined from prior 533 to 408 (-125), attributed to F14-specific test fixture removal during API-WorldModel decoupling
- 3 kiki-api test files (`stream.rs`, `subscriptions.rs`, `server.rs`) retain `kiki-dcs` imports in `#[cfg(test)]` modules only — verified as dev-dependency usage
- Binary wire contract fixtures consumed by both Rust and TypeScript — exemplary cross-language pattern
- Cross-language unified-state fixture test validates Rust → HTTP → TS serialization path
- Contract codegen drift checks cover Rust, rio, and desktop outputs
- Hardware isolation via feature flags (`audio-hardware`, `gamepad`, `vosk-recognition`), `HeadlessAtlasRenderer` for VR, `VaicomMockServer` for DCS
- Transactional patcher tests — backup.rs (1,307 lines), status.rs (1,184 lines), state.rs (553 lines), plan.rs (322 lines), detection.rs (295 lines)
- Audio WS handshake tests — 7 Rust unit tests, 1 integration test, 8 TypeScript lifecycle tests
- SHM v4 regression tests — Rust tests plus OpenXR `shmem_smoke` in Windows CI
- Gauge LUT tests — 11 unit tests for piecewise-linear interpolation
- Indicated<T> tests — 13 tests covering layout, serde, equality, null handling, roundtrip
- **NEW: Marker-based patcher tests** — 29 tests in `markers.rs` covering parsing, SHA-256 verification, legacy fallback, dual-read dispatch, CRLF normalization, marker wrapping/unwrapping; 7 regression tests in `operations.rs` for scope-limited recovery
- **NEW: Generic DCS-BIOS loader tests** — 14 tests in `json_loader.rs` covering JSON parsing, aircraft alias resolution, output type detection, F-14B control verification
- **NEW: Domain type boundary tests** — 13 new tests in `vaicom/recipients.rs` for `CommsRecipient` domain types; existing integration tests migrated to domain-type boundaries
- **NEW: Per-source stale threshold tests** — 4 unit tests for `realtime_stale()` with per-source overrides, 1 integration test
- **NEW: DCS-BIOS path resolution tests** — 5 unit tests covering settings/env cascade branches
- Zero `TODO`/`FIXME` markers across the entire Rust codebase (excellent discipline)
- Zero empty catch blocks in TypeScript

**Remaining Gaps:**

| Gap | Severity |
|-----|----------|
| `kiki-headless` — zero tests (production entry point unvalidated) | HIGH |
| Desktop Playwright coverage is advisory, not merge-blocking (`continue-on-error: true`) | MEDIUM |
| ~50 `unwrap()` calls in runtime-path Rust code (server.rs, handler.rs, capture.rs, ux_events.rs, udp_task.rs, ws_task.rs) — crash risk on hot paths | MEDIUM |

**Code Quality Signals:**

| Signal | Count | Assessment |
|--------|-------|-----------|
| `unwrap()` in non-test Rust | ~1,091 | Concentrated in tooling (patcher/CLI), not runtime |
| `println!`/`eprintln!` in non-test Rust | 39 files | Concentrated in build scripts, CLI, tools — acceptable |
| `console.error`/`console.warn` in desktop TS | 42 instances | Present in stores, hooks, error boundaries |
| `console.error`/`console.warn` in rio TS | 0 | Clean |

### CI/CD & Release (2.8 / 5)

**What exists (validation CI — unchanged):**
- 8 CI jobs: hydrate-lfs, style, rust (Windows self-hosted), typescript-tests, desktop-tests, contract-validation, e2e, desktop-ipc-boundary
- 3 docs jobs: link-check, markdown-lint, validate-docs (Mermaid, ports, paths)
- 6 merge-blocking jobs: style, rust, typescript-tests, desktop-tests, contract-validation, desktop-ipc-boundary
- Dependency auditing: `cargo audit 0.22.1` in rust job, `npm audit --audit-level=moderate` in typescript-tests and desktop-tests jobs
- Cross-language fixture artifact flow — Rust job uploads fixture, contract-validation job downloads and tests
- Contract codegen drift detection covers Rust, rio, and desktop outputs via `scripts/codegen/index.js --check`
- Desktop Playwright job runs on a self-hosted Windows runner with retry logic
- 6 pre-commit hooks: pre-commit (fmt, clippy, lint-staged, Mermaid, doc paths/ports, IPC boundary), commit-msg (conventional commits), pre-push (LFS), post-checkout/commit/merge (LFS)
- LFS migration — 66 binary files with global extension patterns; `hydrate-lfs` job populates cache once
- OpenXR shmem_smoke — cmake + ctest in Windows CI
- Rust cache: persistent `target/` on self-hosted runner with 10 GB ceiling and `cargo clean` pruning

**What doesn't exist (release pipeline — zero):**

| Item | Status |
|------|--------|
| Release CI workflow | Not started |
| `cargo tauri build` exercised in CI | Not started (Tauri CLI 2.10.1 installed but not used for builds) |
| Vosk DLLs / native speech assets validated in bundle outputs | Not started |
| Cargo release profile (LTO, strip, codegen-units) | Not started |
| Version number unification (`workspace.package.version` or equivalent) | Not started — all 10 crates hardcode `0.1.0` |
| Code signing | Not started |
| CHANGELOG.md | Not started |
| Dependabot / Renovate | Not started |

---

## Tier 3: Runtime Operations

### Resilience (3.6 / 5)

**Failure Mode Summary:**

| Source | Failure Behavior | Recovery | Rating |
|--------|-----------------|----------|--------|
| DCS-BIOS UDP | Loops on error, per-source staleness detection | Automatic (UDP connectionless) | 4/5 |
| VAICOM UDP | **Listener dies permanently on socket error** (`?` on `recv_from()` propagates fatal) | None — session-permanent loss | 3/5 |
| DCS Lua TCP | Reconnect loop with 2s retry | Automatic | 4/5 |
| Rio (rio) | Local Lane continues independently | Manual restart only, no crash detection | 3.5/5 |
| Desktop UI render | Root + 12 per-view error boundaries, IPC logging to Rust | Retry for view crashes, Reload for root crash | 4/5 |
| Audio device | Capture and mixer callbacks record panic/CPAL errors; mixer panic degrades to silence | No hot-unplug recovery, no callback restart/supervisor | 3/5 |
| Audio WS | Dedicated :7202 with single-connection atomic guard | Eliminates head-of-line blocking; connection guard prevents double-connect | 4/5 |
| DCS Patcher | Transactional with atomic persistence, `Preparing`/`Committed` phases, marker-based SHA-256 integrity | Crash-safe: incomplete transactions detected and rolled back | 4.5/5 |
| VR headset | SHM v4 multi-consumer protocol; consumer disappearance detected | Informational only | 4/5 |
| **NEW: DCS-BIOS hook chain** | KikiExport now chains with pre-existing hooks (DCS-BIOS, Tacview) via `pcall()` | Chained hook errors caught and logged, do not kill KikiExport | 4/5 |
| **NEW: DCS-BIOS multicast** | Joins multicast on all non-loopback IPv4 interfaces with UNSPECIFIED fallback | Automatic resilience to VPN/multi-adapter routing | 4/5 |
| **NEW: DCS-BIOS JSON path** | Three-level resolution cascade: settings override → USERPROFILE auto-detect → warn | No silent failure; clear warn!() when path unresolvable | 4/5 |

**Supervision model remains flat**: Fire-and-forget `tokio::spawn` tasks in `runtime/mod.rs` with no restart for any task. Proper `Drop` cleanup (Vosk worker joins thread, AudioCapture stops streams) and orphan prevention (Job Objects/process groups), but no health polling or auto-restart.

**Backpressure is consistently non-blocking**: All channels use `try_send` with drop policies. Audio drop counters (`dropped_spsc_samples`, `dropped_drain_chunks`, `dropped_drain_chunks_16k`) surfaced in `AudioHealthSnapshot` and `SessionMetrics`. Non-audio drop metrics are logged only, not machine-queryable.

**NEW: Per-source stale thresholds** (#65): `SourceStatus` now carries optional `stale_threshold: Option<Duration>`. VAICOM sources use 5-second threshold (matching 2-second polling interval + headroom) instead of the global 2-second default. This eliminates the status oscillation where VAICOM data went stale between polls, causing the desktop status pill to flicker every 4 seconds. Genuine disconnects detected within ~7 seconds.

**Material changes this round:** Hook chaining fixes a Lua export overwrite bug that could prevent DCS-BIOS telemetry entirely when KikiExport loaded after DCS-BIOS. Multicast-on-all-interfaces fixes a real failure mode where VPN adapters with lower routing metrics captured multicast traffic. JSON path cascade prevents silent telemetry failure when launched from non-repo-root CWD. Per-source stale thresholds fix a UX regression. These are 4 genuine operational improvements, but the systemic supervision gap and VAICOM permanent-death remain.

### Observability (3.9 / 5)

**Logging posture (current):**
- Uses `log` crate (not `tracing`); structured per-module logging with timestamps and levels
- Main runtime-path stdout/stderr migration is complete. Remaining `println!/eprintln!` concentrated in build scripts, CLI/live-test utilities, EventLogger fallback paths, and test/checkpoint helpers
- Rio has zero bare `catch {}` blocks; all error sites log through pino's error serializer
- Desktop render failures forwarded to Rust via `log_frontend_error` with truncation and component stack
- Desktop UI still contains 42 ad hoc `console.error`/`console.warn` calls in local catch paths

**Health endpoint (operational semantics):**

`GET /health` returns per-subsystem liveness with real-time staleness:

```json
{
  "status": "ok",
  "version": "<CARGO_PKG_VERSION>",
  "uptime_seconds": 3600,
  "ready": true,
  "subsystems": {
    "dcs_bios":      { "connected": true,  "stale": false, "epoch": 42 },
    "dcs_lua":       { "connected": false, "stale": true,  "epoch": 0 },
    "vaicom_state":  { "connected": true,  "stale": false, "epoch": 15 },
    "vaicom_events": { "connected": true,  "stale": false, "epoch": 8 },
    "rio":          { "connected": true,  "stale": false, "epoch": 0 }
  }
}
```

- **Readiness:** `ready = rio_connected && (dcs_bios || dcs_lua || vaicom_state || vaicom_events)`
- **Staleness:** Computed per-request; now uses per-source thresholds (5s for VAICOM, 2s default)
- **HTTP status:** Always 200, even when `ready: false` — cannot drive status-code-based health probes
- **Auth:** `/health` is exempt from Bearer auth (public route)
- **Not covered:** Speech engine and audio subsystem health are not exposed in `/health` (available only through `/v1/state` and desktop Tauri events)
- **Tests:** Dedicated server tests cover subsystem field presence, ready=true, ready=false (rio off), ready=false (no sources), stale detection, and auth bypass

**What does work well:**
- SSE streaming infrastructure (`/v1/stream`) with multi-lane, versioned frames, ring buffer replay (1024 events), `Last-Event-ID` resume, 8-client limit with atomic CAS registration — strongest observability surface
- `SessionMetrics` captures per-session duration, outcome (Dispatched/Fallback/Error/Timeout/AllSilence), drop counters (4 types), latency, grammar swap success
- `AudioHealthSnapshot` carries capture state, RMS, drop counters, and mixer failure fields through unified state / desktop status transport
- Frontend crash logging reaches the Rust log stream
- CLI diagnostic tooling (`kiki-cli doctor/trace/replay/monitor/status`) is feature-rich
- Debug metrics endpoint (`/v1/debug/metrics`) exposes uptime, world model revision, connected sources, stream client count

**What's missing:** No aggregate metrics, no metric export (Prometheus/OTel), no span-based tracing, no cross-process correlation, no error aggregation, no session log retention policy. Speech and audio are still absent from `/health`.

---

## Tier 4: Real-time & Performance

### Performance & Latency (3.4 / 5)

**Well-designed:**
- Audio capture pipeline: lock-free SPSC ring, allocation-free CPAL callback, atomic RMS
- Audio output pipeline: lock-free per-lane SPSC ring buffers plus dedicated `rio-audio-drain` thread; zero mutex acquisitions on CPAL mixer callback hot path
- Dedicated audio WebSocket separates binary PCM frames from tool-execution JSON, reducing tool-call latency
- Speech session metrics with `LATENCY_BUDGET_MS=200` and `LATENCY_CRITICAL_MS=500` thresholds (compile-time ordering assertion)
- Backpressure: consistent `try_send` + drop counters across all channels
- Dual resampling (48kHz → 24kHz for Vosk, 48kHz → 16kHz for WS) with pre-allocated rubato buffers
- Rio batches PCM output frames before forwarding, reducing WS frame overhead

**Critical concerns:**

| Issue | Constraint | Status |
|-------|-----------|--------|
| VR atlas render: 2048x2048 BGRA clear + CPU rasterize + 16MB memcpy | <16ms (60fps) | UNMEASURED — `Instant` captured for opacity animation but not for render timing |
| UDP telemetry: single write lock (WorldModel) + throttled rule-eval lock cycle per DCS-BIOS packet | <2ms per packet | UNMEASURED — dual-lock eliminated by [ADR-018](adr/bios-telemetry-state-ownership.md) |
| Vosk model load: synchronous blocking, no timeout | Before first PTT | RISK — no progress indication |
| No thread priority elevation for any latency-sensitive thread | DCS World competes for CPU | GAP |
| Generic DCS-BIOS extraction: iterates all controls per packet | Proportional to control count | UNMEASURED — same asymptotic cost as prior F14-specific path but now visible |

### Real-time Budget Compliance (3.0 / 5)

**Hard-Deadline Path Inventory:**

| Path | Budget | Timed? | Budget Enforced? | Confidence |
|------|--------|--------|-----------------|------------|
| CPAL input callback | <5ms (audio glitch) | No | No | HIGH |
| CPAL output mixer callback | <5ms (audio glitch) | No | No | MEDIUM |
| VR atlas full_render() | <16ms (60fps) | No | No | LOW |
| Speech finalization pipeline | 200ms / 500ms | Yes | **Yes — active log::warn/error** | MEDIUM |
| UDP DCS-BIOS processing | <2ms per packet | No | No | LOW |

Speech finalization remains the only path with active timing and budget enforcement: `release.rs` compares measured `total_ms` against both `LATENCY_BUDGET_MS` (triggers `log::warn!`) and `LATENCY_CRITICAL_MS` (triggers `log::error!`), and `ux_events.rs` computes `latency_budget_exceeded` from the same constant.

**Measurement Coverage:**
- 1/5 paths timed and budget-enforced (speech finalization)
- 2/5 have drop counters (audio input/output channels)
- 3/5 have no instrumentation at all

---

## Tier 5: Security (4.1 / 5)

**Issue Tracker:**

| # | Issue | Severity | Status | Evidence |
|---|-------|----------|--------|----------|
| 1 | ~~Node WS servers bind to `0.0.0.0`~~ | ~~CRITICAL~~ | **FIXED** (PR #32) | `resolveBindHost()` defaults to `127.0.0.1` (`bind.ts:22`); 12 tests; IPv4-only policy |
| 2 | ~~No authentication on any IPC endpoint~~ | ~~HIGH~~ | **FIXED** (PR #35, [ADR-011](adr/ipc-authentication.md)) | Bearer auth on HTTP, handshake auth on WS, query-param auth on Audio WS |
| 3 | ~~Tauri CSP explicitly disabled~~ | ~~HIGH~~ | **FIXED** (PR #37) | Restrictive CSP: `script-src 'self'`, `object-src 'none'`, `frame-ancestors 'none'` |
| 4 | ~~No CORS on HTTP API~~ | ~~HIGH~~ | **FIXED** (PR #38, [ADR-012](adr/http-cross-origin-policy.md)) | `CorsLayer::new()` deny-all |
| 5 | ~~No `cargo audit` / `npm audit` in CI~~ | ~~HIGH~~ | **FIXED** (PR #33) | Inlined into rust and typescript CI jobs |
| 6 | IPC auth optional when no data dir is configured | MEDIUM | ACCEPTED DESIGN | Development mode intentionally allows no-token startup |
| 7 | Token file permissions race | LOW | OPEN | `ipc_token.rs:63–69`; microsecond window between write and chmod |
| 8 | WS handshake role enforcement | **MEDIUM** | OPEN | `ws_inbound.rs:155` — sets `rio_connected` flag for "rio" role but **does not reject connections with other roles**; audio WS properly enforces "rio_audio" with rejection |
| 9 | VAICOM event listener binds 0.0.0.0 | MEDIUM | UNDOCUMENTED | `events.rs:19` binds to all interfaces while state listener uses 127.0.0.1 — asymmetry not documented in any ADR |

**NEW security changes this round:**

- **Marker-based SHA-256 integrity verification** — `markers.rs` wraps each managed append block with `-- KIKI:PATCH:BEGIN block=<id> v=1 sha256=<hash>` markers. Hash domain is payload-only (exclusive of markers), normalized to LF. Deterministic block detection replaces heuristic byte-matching, eliminating false-drifted reports. Dual-read dispatch falls back to legacy matching for pre-marker installations.
- **VAICOM Lua internalization shifts supply-chain risk model** — 323 MB `third_party/VAICOM-Community` git submodule (C# VoiceAttack plugin repo) replaced with compile-time `vaicom_lua!` macro embedding 8 Lua source files (~120 KB). This eliminates the risk of a malicious upstream update post-compile, but shifts to an embedding model where bugs in the Lua code require recompile + redistribute (no runtime update mechanism). Net: reduces supply-chain attack surface; introduces stale-embedded-code risk. `--vaicom-source` override exists for development but is not evaluated for production safety.
- **DCS hook chaining with pcall** — `KikiExport.lua` now chains with pre-existing hooks via `pcall()`, preventing hook-overwrite attacks where a malicious Export.lua could be silently overwritten. Errors in chained hooks are caught and logged, not propagated.

**Auth coverage:**

| Endpoint | Protocol | Auth Mechanism |
|----------|----------|----------------|
| `/health` | HTTP | Exempt (readiness probe) |
| `/v1/*` (state, stream, command, etc.) | HTTP | `Authorization: Bearer <token>` (constant-time verification) |
| Core WS (Rio) :7200 | WS | `auth_token` in handshake envelope; DCS transport rejects non-"rio" roles; runtime WS tracks role but does not reject (see Issue #8) |
| Audio WS :7202 | WS | `auth_token` in handshake; role="rio_audio" enforced; single-connection guard |
| Rio WS | WS | `auth_token` in handshake |
| Rio Audio WS | WS | `?token=<value>` query param (WS upgrade limitation) |

**Input validation:**
- JSON schema validation before deserialization at API boundary (422 on failure)
- Main WS: `MAX_INBOUND_TEXT_BYTES = 256 KB`; Audio WS: `MAX_AUDIO_HANDSHAKE_BYTES = 4096`
- Capability request reason capped at 128 characters
- URL query string redaction via `redact_url_query()` prevents tokens in logs

**Positive patterns (still in place):** Schema validation at API boundary, version handshake on WebSocket, secret masking in UI, no shell injection (Command::new with explicit args), .gitignore excludes .env files, API keys loaded from environment (not hardcoded), no hardcoded credentials found across entire codebase.

---

## Tier 6: Domain & Safety

### Voice Accuracy & Safety (2.6 / 5)

**CRITICAL finding (unchanged):** Vosk confidence score is captured in `RecognitionOutcome::Intent.confidence` but **NEVER used for dispatch gating** — dispatch accepts no confidence parameter. Any recognized word, regardless of confidence, proceeds to dispatch.

**Grammar coverage:** 247 unique intents (225 common + 22 F-14-specific), all reachable via Fast Lane Vosk grammar. Vocab validation is automated through the contract pipeline.

**Misrecognition risk:** 71 distinct single-word phrases across 47 intents can trigger from a single recognized word with no extra confirmation step (corrected from prior "~30" — automated recount yields 71 phrases across 8 intent files: flight 34, JTAC 13, carrier 11, jester 6, ATC 2, AWACS 2, groundcrew 2, tanker 1). Combined with the absent confidence gating, ambient cockpit noise matching any of these 71 words could trigger an unintended command.

**No undo/cancel mechanism** exists for dispatched Jester or DCS commands. Once a voice-triggered command is accepted, there is no confirmation or cancellation path before execution.

**Data quality strengths (unchanged):** `Indicated<T>` newtype enforces compiler-level distinction between cockpit instrument readings and engineering-truth values. `F14InstrumentPanel` with gauge LUTs provides proper denormalization of non-linear gauges. These strengthen the data foundation but do not address voice safety gaps.

**Strong positives:**
- Ambiguous recipient detection is well-implemented
- Radio gating via [ADR-007](adr/intent-routing-radio-gating.md): frequency-based blocking with `CommResult::Blocked` on mismatch
- Channel assignment per [ADR-006](adr/channel-assignment-rules.md) ensures correct routing
- GroundCrew requires explicit addressing prefix, reducing false positives

**Gaps:**
- Radio realism modes are specified in documentation but have zero implementation
- No safety classification on intent definitions — `IntentEntry` schema has no `safety_level` field; `additionalProperties: false` prevents ad-hoc extension
- No cooldown or cancellation feature exists for Jester or DCS command dispatch; the current hardcoded cooldown map only covers two `SYS.*` actions
- **Zero voice safety improvements in 16 commits** — all changes in this round were architectural (API decoupling, generic loader, patcher) or operational (hook chaining, multicast, stale thresholds)

**Sub-ratings:**

| Aspect | Rating | Weight | Notes |
|--------|--------|--------|-------|
| Confidence Handling | 1 / 5 | **SAFETY-CRITICAL** | Captured, never used — dead code path |
| Misrecognition Consequences | 2 / 5 | **SAFETY-CRITICAL** | 71 single-word phrases, no undo, irreversible commands |
| Safety Boundaries | 3 / 5 | HIGH | Radio gating exists, no command-level safety tiers |
| Grammar Coverage | 4 / 5 | MEDIUM | 247 intents, automated validation |
| Ambiguity Handling | 4 / 5 | MEDIUM | Well-implemented multi-recipient detection |
| Callsign Safety | 4 / 5 | MEDIUM | Explicit addressing for GroundCrew, ADR-governed |

**Weighting:** Consequence-weighted scoring where safety-critical sub-dimensions receive 2x weight: (1×2 + 2×2 + 3×1.5 + 4×1 + 4×1 + 4×1) / 8.5 ≈ 2.6.

---

## Tier 7: Governance

### Traceability (4.8 / 5)

- **Tech debt register: 4.6/5** — 11 active items tracked (up from 9; 3 new items identified, 1 major item retired). The retired item — `api-worldmodel-coupling` — was the highest-risk tech debt in the entire project. `hardcoded-aircraft-and-json-path` is half-resolved (JSON path done, aircraft name open). Active identification of new debt items is healthy governance.
- **ADRs: 4.9/5** — 10 ADRs, all Accepted with good context/rationale. No new ADRs in this round (architectural changes were evolutionary, not decision-point worthy).
- **Roadmap: 4.5/5** — 11 items total (4 complete, 3 active follow-through, 2 planned). Refreshed in commit `e6ab668` to fix stale claims and structural drift.
- **Commits: 4.5/5** — 100% conventional commit compliance across all 1,023 project commits, enforced by shared hooks
- **Contract chain: 4.7/5** — CI-enforced codegen drift spans Rust, rio, and desktop outputs
- **Specs: 4.0/5** — Good spec-to-contract links. System-actions and checklists have explicit verification sections; narrative specs (interaction-model, radio-realism) lack quantitative acceptance criteria.

### Roles & Responsibilities (4.2 / 5)

- **Documentation governance is heavily specified**: AFDS plus the templates and checklists indexed in [docs/guidelines/README.md](guidelines/README.md), with PR triggers and review gates covering review, commit policy, documentation, and project management.
- **PR guideline remains a strong contributor asset:** 348-line document covering title format, description rules, template sections, writing guidance, and pre-merge checklist
- **Boundary documentation is strong**: Core-Runtime invariant in 3 places, Rio has 4 strict rules with verification commands
- **9/10 crates have entry documentation** (README.md, src/README.md, and/or architecture.md). Gap: `kiki-dcs`
- **`contracts/README.md` added 2026-09-11** as the registry of contract authority tiers with the addition rule (register a new artifact under its tier, reconcile duplicate shapes); schema file naming and versioning conventions are still not written down
- **Port allocation**: Automated validation via `scripts/validate-doc-ports.mjs` (superior to static table); 10 port constants verified in CI

---

## Tier 8: Experience

### Usability (4.0 / 5)

**Strengths:**
- VR overlay: 3x3 zone grid, DND flight-phase gating, 3 themes, 4 profiles, accessibility options, desktop zone visualizer. SHM v4 supports multiple simultaneous consumers.
- Fast Lane / Smart Lane interaction model is well-designed for in-cockpit VR use
- `LaunchReadinessView` is a comprehensive pre-flight checklist with clickable navigation
- Toast notification system with severity-appropriate durations and ARIA roles
- CLI tools have exemplary documentation with safety mechanisms
- Root crash page plus 12 view-scoped error boundaries; render failures no longer white-screen the entire desktop app
- Structured desktop command errors normalized in `desktop/src/core/invoke.ts`
- Playwright harness with specs covering navigation, services, state viewer, settings, VR overlay, audio/PTT, and CSP smoke
- Transactional patcher UX — 7 diagnostic file states with rich operator visibility. Privilege minimization reduces UAC prompt frequency.
- Dedicated audio WS eliminates audio dropout during tool-execution
- **NEW: VAICOM status stability** — per-source stale thresholds (#65) eliminate the status pill flicker that occurred every ~4 seconds during normal VAICOM operation

**Remaining Critical Gaps:**

| Gap | Severity | Impact |
|-----|----------|--------|
| Three-terminal dev startup | HIGH | No unified dev script; error-prone onboarding |
| Passive degradation notifications | HIGH | VR pilot won't see desktop status when services fail |
| Placeholder clone URL in getting-started.md | MEDIUM | First repository setup command is still `your-org/kiki.git` |
| No end-user installation guide | MEDIUM | All docs assume developer audience |

---

## Maturity Radar

```mermaid
radar-beta
  title Kiki Maturity Radar
  axis arch["Architecture"], expand["Expandability"], test["Testability"]
  axis cicd["CI/CD"], resilience["Resilience"], observability["Observability"]
  axis perf["Performance"], rt["RT Budget"], security["Security"]
  axis voice["Voice Safety"], trace["Traceability"], rnr["Roles & Responsibilities"], usability["Usability"]

  curve current["Current"]{4.4, 3.8, 4.2, 2.8, 3.6, 3.9, 3.4, 3.0, 4.1, 2.6, 4.8, 4.2, 4.0}
  curve prior["Prior (494f8c6)"]{4.1, 3.2, 4.2, 2.8, 3.5, 3.9, 3.4, 3.0, 4.0, 2.6, 4.7, 4.2, 4.0}

  min 0
  max 5
  graticule polygon
  ticks 5
```

**Governance** remains the strongest zone (Traceability 4.8, Roles 4.2), with **Design Quality** now a close second after the API-WorldModel decoupling (+0.3 Architecture) and generic DCS-BIOS loader (+0.6 Expandability). **Voice Safety remains at 2.6** — the only perspective below 3.0 — with zero safety improvements in 16 commits. CI/CD remains at 2.8. The gap between the highest rating (Traceability 4.8) and the lowest (Voice Safety 2.6) is 2.2 points — the widest spread in the project's history, reflecting deliberate investment in structural quality that has not extended to operational safety.

---

## Priority Actions

### Immediate (hours — high impact, low effort)

1. **Implement confidence-threshold gating for voice dispatch** — Vosk confidence is captured but discarded; 71 distinct single-word phrases across 47 intents can still trigger irreversible actions. *Design decision required:* determine threshold value (suggested: 0.6 default, configurable per-intent), decide if single-word phrases need a higher bar, define the fallback behavior when confidence is below threshold (reject silently, ask for repeat, or route to AI lane). *Carried forward from prior assessment — still unaddressed.*
2. **Return HTTP 503 from `/health` when `ready: false`** — enables health-check-based orchestration instead of status-body parsing. *Carried forward.*
3. **Enforce role rejection on main WebSocket** — `ws_inbound.rs:155` sets `rio_connected` flag for "rio" role but does not reject connections with other roles; audio WS properly enforces this. *Carried forward.*
4. **Add speech and audio subsystems to `/health`** — health data exists in `/v1/state` but is not wired into the main readiness surface. *Carried forward.*
5. **Fix the placeholder clone URL in `docs/getting-started.md`** — the first repository setup command is still `your-org/kiki.git`. *Carried forward.*

### Urgent (days)

1. **Add retry/restart to VAICOM listeners** — single socket error on `recv_from()` kills VAICOM permanently for the entire session; implement exponential backoff + respawn. *Carried forward.*
2. **Add task supervision for critical tokio::spawn tasks** — multiple tasks in `runtime/mod.rs` use fire-and-forget spawn with no restart; a single panic silently kills monitoring. *Carried forward.*
3. **Document or fix VAICOM event listener 0.0.0.0 binding** — `events.rs:19` binds to all interfaces while state listener uses 127.0.0.1; this asymmetry needs an ADR justification or a fix. *Carried forward.*
4. **Add passive degradation notifications for VR pilots** — rated HIGH severity in Usability; VR pilot won't see desktop status when services fail. *Carried forward.*
5. **Make desktop Playwright failures merge-blocking** — current `continue-on-error: true` limits the value of the E2E job. *Carried forward.*
6. **Add Cargo release profile** — `lto = "thin"`, `codegen-units = 1`, `strip = "symbols"`. *Carried forward.*
7. **Unify version numbers** — `workspace.package.version` + sync check; all 10 crates still independently declare `0.1.0`. *Carried forward.*
8. **Create release CI workflow** — `cargo tauri build` + packaged artifact verification + GitHub Releases. *Carried forward.*
9. **Add `kiki-dcs` entry documentation** — only crate without README.md or src/README.md. *Carried forward.*
10. **Create `contracts/README.md`** — 28 schemas and 41 data files with no navigation document. *Done 2026-09-11: the tier registry landed with the documentation-standard update.*
11. **Resolve hardcoded aircraft name** — `CoreRuntime::new()` hardcodes `"F-14B"`; detect from mission/config for multi-aircraft. *New.*

### This Sprint (small items)

1. **Add timing instrumentation to VR full_render()** — 16MB memset + Direct2D with zero timing under hard real-time constraint. *Carried forward.*
2. **Add Dependabot / Renovate** — transitive Cargo dependencies with no automated update mechanism. *Carried forward.*
3. **Add safety classification to intent definitions** — tag intents with `safety_level` (info/action/destructive) to enable tiered confirmation. *Carried forward.*
4. **Decide whether high-consequence Jester/DCS actions need confirmation or cooldowns** — today those command paths have neither. *Carried forward.*
5. **Create unified dev startup script** — reduce three-terminal friction. *Carried forward.*
6. **Audit unsafe blocks in kiki-vr-compositor** — `shmem.rs` and `atlas.rs` contain unsafe FFI code with inline safety comments but no formal audit. *Carried forward.*
7. **Add kiki-headless basic tests** — production entry point with zero test coverage. *Carried forward.*

### This Sprint (major rework — needs design brief first)

1. ~~**Extract `kiki-world-model` from `kiki-api`**~~ — **DONE.** Decoupling achieved via domain types in `kiki-core/src/comms/types.rs` and `BiosMemorySource` trait injection. Different approach than extraction but same outcome: kiki-api no longer depends on kiki-dcs in production.
2. ~~**Generalize telemetry pipeline**~~ — **DONE.** Generic DCS-BIOS loader (`json_loader.rs` + `generic_extract.rs`) replaces F14Telemetry with aircraft-agnostic extraction.
3. **Create provider interface for AI voice** — reduce xAI vendor lock-in. *Requires:* trait definition, abstraction boundary for xAI-specific behavior. *Carried forward.*
4. **Add Rio process crash detection + auto-restart** — *Carried forward.*

### Planned

- Release packaging, distribution, and version-governance work remain Planned at the roadmap level.
- Unstructured `log` crate → `tracing` migration and OTEL export remain long-term observability goals.

---

## Critic Review Notes

This assessment was subjected to a 3-agent adversarial review (fact-checker, structure critic, bias critic) after the initial draft. The following corrections were applied:

### Factual Corrections

| Claim | Initial | Corrected | Source |
|-------|---------|-----------|--------|
| Single-word brevity phrases | Prior: ~30, Initial draft: 47 intents | 71 distinct single-word phrases across 47 intents | Automated recount: 47 counts intents, 71 counts phrases (the risk metric) |
| Total commits | Prior: 1,007 | 1,023 | `git log --oneline \| wc -l` |
| kiki-dcs imports in kiki-api | Prior: 30 production | 0 production, 3 dev-only (test fixtures in `#[cfg(test)]` modules) | Grep verification across `server.rs`, `stream.rs`, `subscriptions.rs` |

### Rating Corrections (2 of 13 adjusted)

| Perspective | Initial Draft | Post-Critic | Reason |
|---|---|---|---|
| Architecture | 4.5 | 4.4 | Hardcoded aircraft name remains; kiki-runtime re-exports all domains (facade, not strict layering) |
| Expandability | 4.0 | 3.8 | CoreRuntime hardcodes "F-14B" — no runtime config to select alternate aircraft; generic loader validated only against F-14B; "exceeds expectations" (4.0) requires evidence beyond architectural readiness |

### Bias Observations

- **Celebratory framing:** 18 "NEW" tags emphasize architectural novelty (prior assessment had 14, same concern raised). Zero NEW improvements in Voice Safety or CI/CD are de-emphasized. The NEW density is warranted by the volume of changes (16 commits) but creates asymmetric visibility.
- **"Valid strategy" framing corrected:** The initial draft described the team's deprioritization of all 5 "Immediate" actions as "valid at this maturity stage." This was revised to acknowledge it as a deliberate choice, not an inevitability — estimated <10 hours total effort for all 5 items.
- **Security risk migration:** VAICOM Lua internalization was initially framed as "eliminates supply-chain risk." Revised to "shifts supply-chain risk model" — the risk migrated from update-time (malicious upstream) to shipping-time (stale embedded code), which is a lateral move, not a pure improvement.
- **Expandability "proven vs ready":** The initial 4.0 rating conflated "well-designed" with "proven." A system with correct interfaces but a hardcoded entry point and zero multi-aircraft testing cannot rate "exceeds expectations."

### Risks Identified by Critics (not in initial draft)

| Risk | Severity | Category |
|------|----------|----------|
| Generic DCS-BIOS loader: runtime JSON parsing — corrupt/missing JSON → empty IngestCoordinator with only warn!() log; pilot may not notice missing telemetry until in-flight | MEDIUM | Resilience / UX |
| Marker-based append: block IDs containing whitespace break attribute parsing (`split_whitespace()`); payload lines matching `-- KIKI:PATCH:END` close block prematurely | LOW | Code Quality |
| VAICOM Lua embedding: stale code requires recompile + redistribute; no runtime update mechanism for production | LOW | Supply Chain |

### Strategy Observation

The 16 commits since the prior assessment focused entirely on architectural improvement (API decoupling, generic loader, patcher enhancement) and operational fixes (hook chaining, multicast, stale thresholds). Zero commits addressed voice safety, CI/CD release, or the 5 "Immediate" priority actions from the prior assessment. This is a **deliberate prioritization choice, not a resource constraint** — the 5 "Immediate" items are estimated at <10 hours total effort combined.

- **Voice Safety (2.6)** has been at or below 3.0 for two consecutive assessments with zero remediation
- **CI/CD (2.8)** has been below 3.0 for three consecutive assessments with zero remediation
- The gap between the highest rating (Traceability 4.8) and the lowest (Voice Safety 2.6) is 2.2 points — the widest in the project's history
- The team chose to build the generic DCS-BIOS loader (614 lines) instead of implementing confidence gating (estimated 50–100 lines) — architecturally defensible but extends voice safety debt

### Perspectives Not Covered

The 13-perspective framework does not assess: accessibility (a11y), internationalization (i18n), data privacy (voice audio sent to cloud xAI), backup/recovery (data directory durability), or developer experience (build times, IDE integration, contribution barriers). These may warrant dedicated perspectives in future assessments.

---

## Rating Scale

| Rating | Meaning |
|--------|---------|
| 1 | Not addressed; blocking for any use |
| 2 | Partially addressed; has critical gaps requiring attention before production |
| 3 | Functional for current stage; has known gaps with mitigation paths |
| 4 | Strong; exceeds typical expectations for project maturity stage |
| 5 | Exemplary; could serve as a reference implementation |

**Note:** The composite score does not weight by consequence severity — interpret individual perspective scores in context. For example, a moderate score in Voice Safety (e.g., missing confidence gating) carries different risk than a higher score in Usability (e.g., remaining UX polish).

**Confidence levels** indicate the evidence basis for each rating:
- **HIGH** — verified directly from source code, configuration, or tooling output
- **MEDIUM** — code-reviewed but not runtime-tested, or only partially measurable
- **LOW** — assessed from documentation or design intent only

## How to Use This Document

- **Repeat quarterly** to track maturity progression. Re-run the same 13 perspectives and compare ratings.
- **Tiers are independent** — a team can focus on one tier without reading the others.
- **Priority Actions are ordered by risk-adjusted impact** — items 1–5 are single-session fixes that eliminate the most severe findings.
- **Each perspective's full agent report** is available for deep-dive reference.
- **Quantitative claims decay** — line counts and test counts change with every commit. Re-verify before citing specific numbers outside this document.
- **Confidence column** indicates how each rating was verified — prioritize improving LOW and MEDIUM confidence ratings by adding instrumentation.
- **Δ column** shows movement from prior assessment — use it to validate that investment is landing where intended.

---

## References

- [Architecture Overview](arch/overview.md)
- [Roadmap](roadmap/README.md)
- [Tech Debt Register](tech-debt/README.md)
- [ADR Index](adr/README.md)
- [Documentation Standard (AFDS)](guidelines/documentation-standard.md)
- [CI Pipeline Architecture](ci/pipeline-architecture.md)
- [Operational Infrastructure Maturity Roadmap](roadmap/operational-infrastructure-maturity.md)
- [Release and Distribution Pipeline Roadmap](roadmap/release-and-distribution-pipeline.md)
- [PR Guideline](guidelines/pr-guideline.md)
- [Workspace Logging Convention (ADR-010)](adr/workspace-logging-convention.md)
- [IPC Auth Token (ADR-011)](adr/ipc-authentication.md)
- [CORS Middleware (ADR-012)](adr/http-cross-origin-policy.md)
- [Dedicated Audio WebSocket (ADR-013)](adr/core-rio-audio-transport.md)
- [VR SHM Multi-Reader Protocol (ADR-014)](adr/vr-overlay-shared-memory-protocol.md)

---

## Change Log

### Rating Movements Since Prior Baseline

| Perspective | Prior | Current | Δ | Notes |
|-------------|-------|---------|---|-------|
| Architecture | 4.1 | 4.4 | **+0.3** | API-WorldModel coupling eliminated (0 production kiki-dcs imports); F14Telemetry deleted; BiosMemorySource trait injection |
| Expandability | 3.2 | 3.8 | **+0.6** | Both active constraints resolved; generic DCS-BIOS loader + parameterized IngestCoordinator; critic-corrected from 4.0 — hardcoded "F-14B" in CoreRuntime and untested multi-aircraft prevent "exceeds expectations" (4.0) |
| Resilience | 3.5 | 3.6 | +0.1 | Hook chaining, multicast-on-all-interfaces, JSON path cascade, per-source stale thresholds; flat supervision unchanged |
| Security | 4.0 | 4.1 | +0.1 | Marker-based SHA-256 integrity; VAICOM Lua internalization shifts supply-chain risk model |
| Traceability | 4.7 | 4.8 | +0.1 | Highest-risk tech debt (api-worldmodel-coupling) retired; docs refreshed |

### Stable Ratings Since Prior Baseline

- Testability: 4.2 / 5 (new marker/loader/domain tests offset TS fixture decline)
- CI/CD & Release: 2.8 / 5 (no release pipeline progress)
- Observability: 3.9 / 5 (no change)
- Performance & Latency: 3.4 / 5 (no instrumentation added)
- Real-time Budget Compliance: 3.0 / 5 (no change)
- Voice Safety: 2.6 / 5 (zero safety commits)
- Roles & Responsibilities: 4.2 / 5 (same gaps)
- Usability: 4.0 / 5 (VAICOM status stability improvement; critical gaps unchanged)

**Critic review applied:** 3 independent critic agents (fact-checker, structure critic, bias critic) challenged ratings, verified facts, and identified missing risks. 2 of 13 ratings were adjusted (Expandability 4.0→3.8, Architecture 4.5→4.4). 1 factual correction (single-word phrases 47→71). See [Critic Review Notes](#critic-review-notes).

### Commits Since Baseline

16 commits from `494f8c6` to `be1bc49`:

| Commit | Summary | Tiers Affected |
|--------|---------|----------------|
| `be1bc49` | fix(runtime): add per-source stale threshold to stop VAICOM status oscillation (#65) | 3, 8 |
| `a9363e1` | feat(patcher): internalize VAICOM Lua scripts — eliminate submodule dependency (#64) | 1, 5 |
| `76813a8` | fix(dcs): chain KikiExport hooks and join multicast on all interfaces (#60) | 3, 5 |
| `e4ab8b8` | fix(runtime): resolve DCS-BIOS JSON path from settings and env (#59) | 3 |
| `166c621` | fix(patcher): allow scope-limited extend after prior scope revert (#58) | 2 |
| `7ccd0f2` | feat(patcher): add marker-based append management with dual-read dispatch (#57) | 1, 2, 5 |
| `83e710b` | fix(patcher): make DCS patch recovery scope-aware | 2 |
| `230bd2f` | refactor(openxr-layer): use HKCU and local build tree for dev install | 8 |
| `e6ab668` | docs: fix stale claims and structural drift in roadmap and tech-debt docs | 7 |
| `bbfff7e` | fix: apply cargo fmt and fix Recipient → CommsRecipient type in PTT test | 2 |
| `f746bc7` | chore(docs): close api-worldmodel-coupling tech debt and update architecture docs | 1, 7 |
| `3ce47b7` | refactor(api): replace DcsBiosParser with BiosMemorySource trait at DeltaEngine boundary | 1, 2 |
| `d663636` | refactor(api): replace VaicomState/Recipient/RadioEvent with domain types at WorldModel boundary | 1, 2 |
| `37295b7` | refactor(api): replace TelemetryPayload with LuaSnapshot at WorldModel boundary | 1, 2 |
| `55b9596` | feat(dcs): replace F14-specific telemetry with generic DCS-BIOS loader (#56) | 1, 2 |
| `c7c859b` | docs: refresh maturity profile with zero-base analysis and critic review (#55) | 7 |

### Delivered Changes Since Prior Baseline

- ~~**API-WorldModel decoupling**~~ — Done (3 refactor commits: LuaSnapshot boundary, domain types, BiosMemorySource trait; kiki-dcs moved to dev-dependencies; tech debt item retired)
- ~~**Generic DCS-BIOS loader**~~ — Done (#56; json_loader.rs + generic_extract.rs; F14Telemetry and 18,500+ lines of hand-maintained catalog deleted; IngestCoordinator parameterized by aircraft_id)
- ~~**VAICOM Lua internalization**~~ — Done (#64; 323 MB submodule eliminated; compile-time embedding via vaicom_lua! macro; --vaicom-source dev override preserved)
- ~~**Marker-based patcher append management**~~ — Done (#57; KIKI:PATCH:BEGIN/END markers with SHA-256 integrity; dual-read dispatch with legacy fallback)
- ~~**DCS hook chaining and multicast resilience**~~ — Done (#60; pcall-based hook chaining; join_multicast_on_all for VPN-resilient multicast)
- ~~**DCS-BIOS JSON path resolution**~~ — Done (#59; settings → USERPROFILE cascade; no silent failure)
- ~~**Per-source stale thresholds**~~ — Done (#65; VAICOM 5s threshold; eliminates status oscillation)
- ~~**Scope-aware patcher recovery**~~ — Done (#58; extend-after-revert permitted within scope)
