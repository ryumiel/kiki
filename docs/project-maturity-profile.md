# Kiki Project Maturity Profile

> **Status:** Sixth assessment
> **Date:** 2026-03-27
> **Commit:** `494f8c6` (feat(core): add Indicated<T> newtype for cockpit instrument provenance (#54))
> **Prior baseline:** `d928a0a` (2026-03-23) — [diff: 11 commits](#commits-since-baseline)
> **Method:** Full zero-base refresh of all 13 perspectives using parallel analysis agents against the current repository state, grounded in source code, documentation, workflows, configuration, and git-history evidence. This pass incorporated the dedicated audio WebSocket (#48), transactional dcs-patcher (#49), VR SHM v4 consumer rollout (#50), F-14 instrument panel extraction with gauge LUTs (#51), LFS migration (#52), doc validation (#53), and Indicated<T> newtype (#54). Ratings use simple unweighted average for the composite. See [Rating Scale](#rating-scale) for anchor definitions and the Confidence column for evidence basis.
> **Scope:** Full repository — 10 Rust crates, Tauri desktop app, Rio (rio/), VR overlay, contracts, CI, docs
> **Caveat:** Quantitative claims (line counts, test counts) reflect the codebase at the commit above and decay with each subsequent commit. Re-run to refresh.

---

## Executive Summary

| Tier | Perspective | Rating | Δ | Confidence | Verdict |
|------|------------|--------|---|------------|---------|
| **1. Design Quality** | Architecture | 4.1 / 5 | +0.1 | HIGH | Dedicated audio WS, transactional patcher, SHM v4, instrument panel extraction, and Indicated<T> are real advances; API-WorldModel coupling (30 imports, "highest-risk tech debt") and F14Telemetry hard-lock constrain the score |
| | Expandability | 3.2 / 5 | +0.2 | HIGH | Instrument panel tagged enum and gauge LUTs move toward multi-aircraft; xAI tool catalog and system prompt coupling resolved; F14Telemetry and IngestCoordinator still locked |
| **2. Verification & Delivery** | Testability | 4.2 / 5 | — | HIGH | ~1,807 Rust tests, ~1,365 TS assertions (unit + E2E), strong cross-language fixtures; offset by ~50 `unwrap()` calls in runtime paths, advisory-only E2E, zero kiki-headless tests |
| | CI/CD & Release | 2.8 / 5 | — | HIGH | Validation CI is strong (6 merge-blocking jobs, contract drift, dependency auditing); LFS migration improves hygiene; but release automation is completely absent — zero CD |
| **3. Runtime Operations** | Resilience | 3.5 / 5 | -0.2 | MEDIUM | Dedicated audio WS eliminates head-of-line blocking; transactional patcher has atomic persistence; but flat supervision model is systemic — VAICOM permanent-death, no task restart, no audio hot-unplug recovery (critic-corrected: prior 3.7 was generous) |
| | Observability | 3.9 / 5 | -0.1 | HIGH | AudioHealthSnapshot in unified state, SSE ring-buffer replay, CLI diagnostics; /health still omits speech and audio; no structured tracing (log crate only), no OTEL/Prometheus; 42 ad-hoc console.error/warn in desktop |
| **4. Real-time & Performance** | Performance & Latency | 3.4 / 5 | — | MEDIUM | Lock-free mixer callback intact; dedicated audio WS reduces tool-execution latency; VR full_render() still untimed |
| | Real-time Budget Compliance | 3.0 / 5 | — | MEDIUM | Speech finalization budget enforced; 4 of 5 paths still uninstrumented |
| **5. Security** | Security | 4.0 / 5 | +0.1 | HIGH | Transactional patcher eliminates kiki-elevated-helper, adds symlink rejection and privilege minimization; audio WS role enforcement ("rio_audio"); main WS does not reject non-rio roles; VAICOM event listener binds 0.0.0.0 (undocumented) |
| **6. Domain & Safety** | Voice Accuracy & Safety | 2.6 / 5 | -0.4 | MEDIUM | 247-intent grammar reachable; Indicated<T> improves data correctness; **confidence score captured but NEVER gated — safety-critical sub-rating 1/5 demands higher weight than grammar coverage; single-word commands trigger irreversible actions with no undo** |
| **7. Governance** | Traceability | 4.7 / 5 | +0.1 | HIGH | 10 ADRs (+2: ADR-013, ADR-014), 4 tech debt items retired, roadmap/debt validated against codebase (#53) |
| | Roles & Responsibilities | 4.2 / 5 | — | HIGH | Process guidance strong; 9 of 10 crates documented; kiki-dcs and contracts/README.md still missing |
| **8. Experience** | Usability | 4.0 / 5 | -0.1 | HIGH | Transactional patcher with rich diagnostics (7 file states), VR overlay, error boundaries; offset by broken getting-started clone URL, three-terminal dev startup, and no passive degradation notifications for VR pilots |

**Composite: 3.7 / 5** (unweighted average of 13 perspectives, unchanged from prior; individual movements cancel out)
- Median: 3.9 | Floor: 2.6 (Voice Safety)
- Score distribution: 11 of 13 perspectives >= 3.0; 2 below (Voice Safety 2.6, CI/CD 2.8)
- Critical-risk perspectives: **Voice Safety (2.6 — confidence never gated, irreversible single-word commands)**, CI/CD (2.8 — zero release automation), RT Budget (3.0 — 4/5 paths uninstrumented)
- Largest single movements: Voice Safety -0.4 (re-weighted for safety-critical sub-dimensions); Expandability +0.2; Resilience -0.2 (critic-corrected)
- **Critic review applied:** 4 independent critic agents challenged ratings, verified facts, and identified missing risks. 8 of 13 ratings were adjusted downward to correct optimistic bias. See [Critic Review Notes](#critic-review-notes).

---

## Tier 1: Design Quality

### Architecture (4.1 / 5)

**Strengths:**
- Compile-enforced crate layering: `kiki-core` has zero workspace dependencies (verified by Cargo.toml grep). The invariant "core never depends on runtime" is documented in 3 places and enforced by the dependency graph. Zero invariant violations found in zero-base analysis.
- Clean unidirectional dependency DAG across 10 crates: Leaves (core) → Domain (dcs, speech) → API → Runtime → Entry Points (desktop, headless), acyclic, with `cfg(windows)` gating for VR.
- Contract-first design with 28 JSON schemas plus 41 data definition files in `contracts/`, runtime schema validation on both sides, and generated outputs for Rust plus both TypeScript consumers (`rio/` and `desktop/`). Codegen drift detection spans all three targets.
- Two-lane model (Local Lane deterministic/offline vs AI Lane cloud/best-effort) cleanly separates safety-critical and best-effort paths. No cross-lane type coupling; `kiki-core` does not import Rio types; speech/orchestrator.rs owns the fallback decision boundary.
- **NEW: Dedicated audio WebSocket on :7202** (ADR-013) separates binary PCM frames from tool-execution JSON, eliminating head-of-line blocking. Single-connection atomic guard, `rio_audio` role enforcement, and handshake-based port discovery.
- **NEW: Transactional dcs-patcher** replaces the old `kiki-elevated-helper` crate with install-scoped patcher state, atomic persistence, `Preparing`/`Committed` transaction phases, pure patch planning, and privilege minimization (status stays non-elevated, apply/revert self-elevate only when required).
- **NEW: SHM protocol v4** (ADR-014) replaces v3 triple-buffer with four-slot coherent-frame protocol supporting multiple simultaneous VR consumers. Full-stack rollout: Rust producer, checked-in C ABI header, and OpenXR C++ consumer.
- **NEW: Instrument panel extraction** with `F14InstrumentPanel` and `InstrumentPanel` tagged enum providing proper source separation between Lua engineering truth and DCS-BIOS cockpit instrument readings. Data-driven gauge denormalization via `contracts/aircraft/f-14/gauge-luts.json` with piecewise-linear interpolation for non-linear gauges (IAS, radar alt, TIT).
- **NEW: Indicated<T> newtype** — zero-cost `#[repr(transparent)]` wrapper enforcing compiler-level separation between instrument indications and engineering-truth values. No `Deref`, `From`, arithmetic traits, or `Default` — every extraction requires explicit `.into_inner()`.
- `kiki-runtime` re-exports runtime-facing types and helpers, allowing `kiki-desktop` to depend on `kiki-runtime` instead of pulling `kiki-core`, `kiki-speech`, `kiki-api`, and `kiki-dcs` directly.
- 8 major shared dependency groups centralized in `[workspace.dependencies]`, reducing manifest drift.
- Structured logging infrastructure across both Rust and TypeScript with proper timestamps, levels, and module context (ADR-010).

**Key Risks:**
- **API-WorldModel coupling** (highest-risk tech debt): `kiki-api` imports `kiki-dcs` internals (`F14Telemetry`, `VaicomState`, `Recipient` — 30 imports across world_model, bios_mapping, state_contract, stream, and subscriptions modules). This is intentional (kiki-api reconciles DCS adapter outputs into unified contracts) but blocks clean multi-aircraft support and independent API testing. A system whose single most dangerous structural debt is an architectural coupling within its core domain boundary cannot rate architecture above 4.
- **Telemetry hard lock:** `F14Telemetry` with 40+ references in `kiki-dcs` and the ingest coordinator remain F-14-only.

### Expandability (3.2 / 5)

**What's data-driven (ready for extension):**
- Intent catalog — filesystem-scanned `contracts/intents/`, zero code changes to add new intents
- Aircraft definition schema — `contracts/aircraft/{id}/` with validated JSON; `AircraftDefinition::load(id)` with case-insensitive matching
- **NEW: Gauge lookup tables** — `contracts/aircraft/f-14/gauge-luts.json` with piecewise-linear interpolation; new aircraft gauges only require data files
- **NEW: InstrumentPanel tagged enum** — `F14InstrumentPanel` variant alongside the enum; new aircraft variants plug in at the enum level
- Speech backend trait — `RecognizerBackend` with 5 async methods
- VR DND phases — `Vec<String>` configurable via JSON
- xAI tool catalog — **resolved**: schema-driven from Rio responses, no hardcoding in Core
- System prompt — **resolved**: delegated to Rio; Core provides validation context only

**What's hardcoded (blocks multi-aircraft/multi-provider):**

| Component | Coupling | Status | Effort to Generalize |
|-----------|----------|--------|---------------------|
| DCS-BIOS telemetry | `F14Telemetry` with 40+ hardcoded control IDs | Active constraint | Major rework |
| Ingest coordinator | Directly coupled to `F14Telemetry` | Encapsulated, not exposed in public API | Major rework |
| Aircraft definition loader | Data-driven with `AircraftDefinition::load(id)` | Partially resolved | Small — add data files |
| AI voice provider | `XaiRealtimeClient` concrete class | Config-abstracted (string keys only in Core) | Medium rework |
| Rule engine | Self-contained, no aircraft-specific hardcoding found | Encapsulated | Medium rework for extensibility |

5 of 7 original coupling points have been resolved or encapsulated. The 2 remaining active constraints (F14Telemetry binding and IngestCoordinator coupling) require major rework tracked in the roadmap.

---

## Tier 2: Verification & Delivery

### Testability (4.2 / 5)

**Coverage:**
- ~1,807 Rust `#[test]` / `#[tokio::test]` functions across 168 files in workspace crates and test modules (+100 from prior baseline)
- ~1,244 TypeScript unit test assertions (`expect()` calls) across `rio/` (711) and `desktop/` (533), plus 121 E2E assertions in 9 Playwright specs
- 9 integration test files with 85 test annotations across kiki-api, kiki-dcs, kiki-runtime, kiki-tools, kiki-vr-compositor, and kiki-vr
- Binary wire contract fixtures consumed by both Rust and TypeScript — exemplary cross-language pattern
- Cross-language unified-state fixture test validates Rust → HTTP → TS serialization path
- Contract codegen drift checks cover Rust, rio, and desktop outputs
- Hardware isolation via feature flags (`audio-hardware`, `gamepad`, `vosk-recognition`), `HeadlessAtlasRenderer` for VR, `VaicomMockServer` for DCS
- **NEW: Transactional patcher tests** — backup.rs (1,307 lines), status.rs (1,184 lines), state.rs (553 lines), plan.rs (322 lines), detection.rs (295 lines) with rich diagnostic coverage
- **NEW: Audio WS handshake tests** — 7 Rust unit tests for handshake validation, 1 integration test, 8 TypeScript lifecycle tests
- **NEW: SHM v4 regression tests** — Rust tests plus OpenXR `shmem_smoke` running in Windows CI
- **NEW: Gauge LUT tests** — 11 unit tests for piecewise-linear interpolation behavior
- **NEW: Indicated<T> tests** — 13 tests covering layout assertions, serde transparency, equality, null handling, and roundtrip serialization
- Zero `TODO`/`FIXME` markers across the entire codebase (excellent discipline)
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
| `unwrap()` in non-test Rust | 1,074 | Concentrated in tooling (patcher/CLI), not runtime |
| `println!`/`eprintln!` in non-test Rust | 39 files | Concentrated in build scripts, CLI, tools — acceptable |
| `console.error`/`console.warn` in desktop TS | 42 instances | Present in stores, hooks, error boundaries |
| `console.error`/`console.warn` in rio TS | 0 | Clean |

### CI/CD & Release (2.8 / 5)

**What exists (validation CI — stronger):**
- 8 CI jobs: hydrate-lfs, style, rust (Windows self-hosted), typescript-tests, desktop-tests, contract-validation, e2e, desktop-ipc-boundary
- 3 docs jobs: link-check, markdown-lint, validate-docs (Mermaid, ports, paths)
- 6 merge-blocking jobs: style, rust, typescript-tests, desktop-tests, contract-validation, desktop-ipc-boundary
- Dependency auditing: `cargo audit 0.22.1` in rust job, `npm audit --audit-level=moderate` in typescript-tests and desktop-tests jobs
- Cross-language fixture artifact flow — Rust job uploads fixture, contract-validation job downloads and tests
- Contract codegen drift detection covers Rust, rio, and desktop outputs via `scripts/codegen/index.js --check`
- Desktop Playwright job runs on a self-hosted Windows runner with retry logic
- 6 pre-commit hooks: pre-commit (fmt, clippy, lint-staged, Mermaid, doc paths/ports, IPC boundary), commit-msg (conventional commits), pre-push (LFS), post-checkout/commit/merge (LFS)
- **NEW: LFS migration** — 66 binary files migrated to LFS with global extension patterns; `hydrate-lfs` job populates cache once for all downstream CI consumers
- **NEW: OpenXR shmem_smoke** — cmake + ctest runs in Windows CI, uploads failure logs as artifacts
- Rust cache: persistent `target/` on self-hosted runner with 10 GB ceiling and `cargo clean` pruning

**What doesn't exist (release pipeline — zero):**

| Item | Status |
|------|--------|
| Release CI workflow | Not started |
| `cargo tauri build` exercised in CI | Not started |
| Vosk DLLs / native speech assets validated in bundle outputs | Not started |
| Cargo release profile (LTO, strip, codegen-units) | Not started |
| Version number unification (`workspace.package.version` or equivalent) | Not started — all crates hardcode `0.1.0` |
| Code signing | Not started |
| CHANGELOG.md | Not started |
| Dependabot / Renovate | Not started |

---

## Tier 3: Runtime Operations

### Resilience (3.5 / 5)

**Failure Mode Summary:**

| Source | Failure Behavior | Recovery | Rating |
|--------|-----------------|----------|--------|
| DCS-BIOS UDP | Loops on error, 2s staleness detection | Automatic (UDP connectionless) | 4/5 |
| VAICOM UDP | **Listener dies permanently on socket error** (`?` on `recv_from()` propagates fatal) | None — session-permanent loss | 3/5 |
| DCS Lua TCP | Reconnect loop with 2s retry | Automatic | 4/5 |
| Rio (rio) | Local Lane continues independently | Manual restart only, no crash detection | 3.5/5 |
| Desktop UI render | Root + 12 per-view error boundaries, IPC logging to Rust | Retry for view crashes, Reload for root crash | 4/5 |
| Audio device | Capture and mixer callbacks record panic/CPAL errors; mixer panic degrades to silence | No hot-unplug recovery, no callback restart/supervisor | 3/5 |
| Audio WS | **NEW: Dedicated :7202 with single-connection atomic guard** | Eliminates head-of-line blocking; connection guard prevents double-connect | 4/5 |
| DCS Patcher | **NEW: Transactional with atomic persistence**, `Preparing`/`Committed` phases, richer diagnostics (7 file states) | Crash-safe: incomplete transactions detected and rolled back | 4.5/5 |
| VR headset | SHM v4 multi-consumer protocol; consumer disappearance detected | Informational only | 4/5 |

**Supervision model is flat**: Fire-and-forget `tokio::spawn` with no restart for watching tasks (`watch_process_status`, `watch_world_model`, `watch_audio_health`). Proper `Drop` cleanup (Vosk worker joins thread, AudioCapture stops streams) and orphan prevention (Job Objects/process groups), but no health polling or auto-restart for any component.

**Backpressure is consistently non-blocking**: All channels use `try_send` with drop policies. Audio drop counters (`dropped_spsc_samples`, `dropped_drain_chunks`, `dropped_drain_chunks_16k`) are surfaced in `AudioHealthSnapshot` and `SessionMetrics`. Non-audio drop metrics are logged only, not machine-queryable.

The material changes this round: dedicated audio WebSocket eliminates the primary head-of-line blocking path between audio and tool execution. The transactional patcher provides crash-safe atomic persistence with 7-state file diagnostics. The SHM v4 multi-consumer protocol improves VR overlay reliability.

**Critic-corrected assessment:** The prior rating of 3.7 was generous because it treated the flat supervision model as a collection of independent localized gaps rather than a systemic architectural defect. In reality, fire-and-forget `tokio::spawn` with no restart applies to *every* watching task — a single panic in any monitoring path silently and permanently degrades the system. Combined with VAICOM's permanent-death failure mode (a single UDP `recv_from()` error terminates the listener for the entire session) and zero audio hot-unplug recovery, the runtime resilience posture is below "functional for current stage" on the supervision axis, even as backpressure handling and error containment are well-designed. The revised 3.5 rating reflects the systemic nature of the supervision gap while crediting the genuine strengths in backpressure and channel design.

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
    "dcsBios":      { "connected": true,  "stale": false, "epoch": 42 },
    "dcsLua":       { "connected": false, "stale": true,  "epoch": 0 },
    "vaicomState":  { "connected": true,  "stale": false, "epoch": 15 },
    "vaicomEvents": { "connected": true,  "stale": false, "epoch": 8 },
    "rio":          { "connected": true,  "stale": false, "epoch": 0 }
  }
}
```

- **Readiness:** `ready = rio_connected && (dcsBios || dcsLua || vaicomState || vaicomEvents)`
- **Staleness:** Computed per-request via `Instant::elapsed() > 2s` — not cached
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

**What's missing:** No aggregate metrics, no metric export (Prometheus/OTel), no span-based tracing, no cross-process correlation, no error aggregation, no session log retention policy. Speech and audio are still absent from `/health`.

---

## Tier 4: Real-time & Performance

### Performance & Latency (3.4 / 5)

**Well-designed:**
- Audio capture pipeline: lock-free SPSC ring, allocation-free CPAL callback, atomic RMS
- Audio output pipeline: lock-free per-lane SPSC ring buffers plus dedicated `rio-audio-drain` thread; zero mutex acquisitions on CPAL mixer callback hot path
- **NEW: Dedicated audio WebSocket** separates binary PCM frames from tool-execution JSON, reducing tool-call latency by eliminating audio head-of-line blocking
- Speech session metrics with `LATENCY_BUDGET_MS=200` and `LATENCY_CRITICAL_MS=500` thresholds (compile-time ordering assertion)
- Backpressure: consistent `try_send` + drop counters across all channels
- Dual resampling (48kHz → 24kHz for Vosk, 48kHz → 16kHz for WS) with pre-allocated rubato buffers
- Rio batches PCM output frames before forwarding, reducing WS frame overhead

**Critical concerns:**

| Issue | Constraint | Status |
|-------|-----------|--------|
| VR atlas render: 2048x2048 BGRA clear + CPU rasterize + 16MB memcpy | <16ms (60fps) | UNMEASURED — `Instant` captured for opacity animation but not for render timing |
| UDP telemetry: write locks per DCS-BIOS packet | <2ms per packet | UNMEASURED |
| Vosk model load: synchronous blocking, no timeout | Before first PTT | RISK — no progress indication |
| No thread priority elevation for any latency-sensitive thread | DCS World competes for CPU | GAP |

### Real-time Budget Compliance (3.0 / 5)

**Hard-Deadline Path Inventory:**

| Path | Budget | Timed? | Budget Enforced? | Confidence |
|------|--------|--------|-----------------|------------|
| CPAL input callback | <5ms (audio glitch) | No | No | HIGH |
| CPAL output mixer callback | <5ms (audio glitch) | No | No | MEDIUM |
| VR atlas full_render() | <16ms (60fps) | No | No | LOW |
| Speech finalization pipeline | 200ms / 500ms | Yes | **Yes — active log::warn/error** | MEDIUM |
| UDP DCS-BIOS processing | <2ms per packet | No | No | LOW |

Speech finalization remains the only path with active timing and budget enforcement: `release.rs` compares measured `total_ms` against both `LATENCY_BUDGET_MS` (triggers `log::warn!`) and `LATENCY_CRITICAL_MS` (triggers `log::error!`), and `ux_events.rs` computes `latencyBudgetExceeded` from the same constant.

**Measurement Coverage:**
- 1/5 paths timed and budget-enforced (speech finalization)
- 2/5 have drop counters (audio input/output channels)
- 3/5 have no instrumentation at all

---

## Tier 5: Security (4.0 / 5)

**Issue Tracker:**

| # | Issue | Severity | Status | Evidence |
|---|-------|----------|--------|----------|
| 1 | ~~Node WS servers bind to `0.0.0.0`~~ | ~~CRITICAL~~ | **FIXED** (PR #32) | `resolveBindHost()` defaults to `127.0.0.1` (`bind.ts:22`); 12 tests; IPv4-only policy rejects hostnames/IPv6 |
| 2 | ~~No authentication on any IPC endpoint~~ | ~~HIGH~~ | **FIXED** (PR #35, ADR-011) | Bearer auth on HTTP `/v1/*`, handshake auth on WS, query-param auth on Audio WS; `/health` exempt |
| 3 | ~~Tauri CSP explicitly disabled (`"csp": null`)~~ | ~~HIGH~~ | **FIXED** (PR #37) | Restrictive CSP: `script-src 'self'`, `object-src 'none'`, `frame-ancestors 'none'` |
| 4 | ~~No CORS on HTTP API~~ | ~~HIGH~~ | **FIXED** (PR #38, ADR-012) | `CorsLayer::new()` deny-all; tests verify no `Access-Control-Allow-Origin` on cross-origin |
| 5 | ~~No `cargo audit` / `npm audit` in CI~~ | ~~HIGH~~ | **FIXED** (PR #33) | Inlined into rust and typescript CI jobs |
| 6 | IPC auth optional when no data dir is configured | MEDIUM | ACCEPTED DESIGN | Development mode intentionally allows no-token startup |
| 7 | Token file permissions race | LOW | OPEN | `ipc_token.rs:63–69`; microsecond window between write and chmod |
| 8 | WS handshake role enforcement | **MEDIUM** | OPEN | `ws_inbound.rs:155` — sets `rio_connected` flag for "rio" role but **does not reject connections with other roles**; audio WS properly enforces "rio_audio" with rejection |
| 9 | VAICOM event listener binds 0.0.0.0 | MEDIUM | UNDOCUMENTED | `events.rs:18–20` binds to all interfaces while state listener uses 127.0.0.1 — asymmetry is not documented or justified in any ADR |

**NEW security changes this round:**

- **Transactional patcher eliminates kiki-elevated-helper** — reduced attack surface. The old model ran an entire helper binary as elevated; the new model self-elevates only for apply/revert operations while keeping status non-elevated.
- **Symlink rejection** in patcher file operations — prevents symlink-based path traversal attacks on DCS installation directories.
- **Audio WS role enforcement** — dedicated :7202 WebSocket requires `role: "rio_audio"` in handshake, with single-connection atomic guard preventing double-connect.
- **Constant-time token comparison** — `subtle::ConstantTimeEq` prevents timing side-channel attacks on IPC tokens.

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

**Misrecognition risk:** ~30 single-word brevity phrases (`ball`, `clara`, `chaff`, `ecm`, etc.) can trigger from a single recognized word with no extra confirmation step. Combined with the absent confidence gating, ambient cockpit noise matching a brevity word could trigger an unintended command.

**No undo/cancel mechanism** exists for dispatched Jester or DCS commands. Once a voice-triggered command is accepted, there is no confirmation or cancellation path before execution.

**Data quality improvement (NEW):** `Indicated<T>` newtype improves the correctness of data flowing through the dispatch pipeline by enforcing compiler-level distinction between cockpit instrument readings (which can be wrong due to malfunction, lamp test, sensor fault) and engineering-truth values. `F14InstrumentPanel` with gauge LUTs provides proper denormalization of non-linear gauges. These improvements strengthen the data foundation but do not directly address the voice safety gaps.

**Strong positives:**
- Ambiguous recipient detection is well-implemented
- Radio gating via ADR-007: frequency-based blocking with `CommResult::Blocked` on mismatch
- Channel assignment per ADR-006 ensures correct routing
- GroundCrew requires explicit addressing prefix, reducing false positives

**Gaps:**
- Radio realism modes are specified in documentation but have zero implementation
- No safety classification on intent definitions — `IntentEntry` schema has no `safety_level` field
- No cooldown or cancellation feature exists for Jester or DCS command dispatch; the current hardcoded cooldown map only covers two `SYS.*` actions

**Sub-ratings:**

| Aspect | Rating | Weight | Notes |
|--------|--------|--------|-------|
| Confidence Handling | 1 / 5 | **SAFETY-CRITICAL** | Captured, never used — dead code path |
| Misrecognition Consequences | 2 / 5 | **SAFETY-CRITICAL** | Single-word triggers, no undo, irreversible commands |
| Safety Boundaries | 3 / 5 | HIGH | Radio gating exists, no command-level safety tiers |
| Grammar Coverage | 4 / 5 | MEDIUM | 247 intents, automated validation |
| Ambiguity Handling | 4 / 5 | MEDIUM | Well-implemented multi-recipient detection |
| Callsign Safety | 4 / 5 | MEDIUM | Explicit addressing for GroundCrew, ADR-governed |

**Weighting note (critic-corrected):** The prior assessment used unweighted averaging of these sub-ratings, producing 3.0. This masked that the two most safety-critical dimensions (confidence handling and misrecognition consequences) scored 1/5 and 2/5 respectively. A voice companion that dispatches irreversible cockpit commands from single misrecognized words with no confidence gating is below "functional for current stage" on the safety axis. The revised 2.6 rating applies consequence-weighted scoring where safety-critical sub-dimensions receive 2x weight: (1×2 + 2×2 + 3×1.5 + 4×1 + 4×1 + 4×1) / 8.5 ≈ 2.6.

---

## Tier 7: Governance

### Traceability (4.7 / 5)

- **Tech debt register: 4.5/5** — 9 active items tracked; 4 items retired since prior baseline (shared-audio-control-websocket, vr-shm-multi-consumer, desktop-css-minify-warning, elevated-helper-testability-gap). Debt is being actively resolved, not just accumulated.
- **ADRs: 4.9/5** — 10 ADRs (+2: ADR-013 dedicated audio WebSocket, ADR-014 VR SHM multi-reader protocol), all Accepted with good context/rationale.
- **Roadmap: 4.5/5** — 11 items total (4 complete with closeout notes, 3 active follow-through, 2 planned with quantified gaps). Validated against codebase in commit c1b3b51. Recent updates March 26–27.
- **Commits: 4.5/5** — 100% conventional commit compliance across all 1,007 project commits, enforced by shared hooks
- **Contract chain: 4.7/5** — CI-enforced codegen drift now spans Rust, rio, and desktop outputs
- **Specs: 4.0/5** — Good spec-to-contract links. System-actions and checklists have explicit verification sections; narrative specs (interaction-model, radio-realism) lack quantitative acceptance criteria.

### Roles & Responsibilities (4.2 / 5)

- **Documentation governance is exceptional**: AFDS v2 standard, 6 templates (ADR, module, roadmap, tech-debt, PR, code-review), PR triggers, review gates. 13 guideline documents covering review, commit policy, documentation, and project management.
- **PR guideline remains a strong contributor asset:** 348-line document covering title format, description rules, template sections, writing guidance, and pre-merge checklist
- **Boundary documentation is strong**: Core-Runtime invariant in 3 places, Rio has 4 strict rules with verification commands
- **9/10 crates have entry documentation** (README.md, src/README.md, and/or architecture.md). Gap: `kiki-dcs`
- **No `contracts/README.md`** defining schema naming, versioning, or addition process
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
- Playwright harness with 9 specs covering navigation, services, state viewer, settings, VR overlay, audio/PTT, and CSP smoke
- **NEW: Transactional patcher UX** — 7 diagnostic file states (Vanilla/Patched/Drifted/Partial/UnmanagedPatched/Preparing/Unknown) give operators clear visibility into DCS installation health. Privilege minimization reduces UAC prompt frequency (status runs non-elevated).
- **NEW: Dedicated audio WS** eliminates audio dropout during tool-execution on the main WS channel

**Remaining Critical Gaps:**

| Gap | Severity | Impact |
|-----|----------|--------|
| Three-terminal dev startup | HIGH | No unified dev script; error-prone onboarding |
| Passive degradation notifications | HIGH | VR pilot won't see desktop status when services fail |
| Placeholder clone URL in getting-started.md | MEDIUM | First repository setup command is still wrong |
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

  curve current["Current"]{4.1, 3.2, 4.2, 2.8, 3.5, 3.9, 3.4, 3.0, 4.0, 2.6, 4.7, 4.2, 4.0}
  curve prior["Prior (d928a0a)"]{4.0, 3.0, 4.2, 2.8, 3.7, 4.0, 3.4, 3.0, 3.9, 3.0, 4.6, 4.2, 4.1}

  min 0
  max 5
  graticule polygon
  ticks 5
```

**Governance** remains the strongest zone (Traceability 4.7, Roles 4.2). **Voice Safety dropped to 2.6** after critic review applied consequence-weighted scoring to sub-dimensions — confidence gating (1/5) and misrecognition consequences (2/5) are safety-critical and can no longer be masked by grammar coverage (4/5). CI/CD remains at 2.8. The prior assessment's narrative of "all perspectives >= 3.0" was corrected: voice safety is now honestly below the 3.0 "functional" threshold.

---

## Priority Actions

### Immediate (hours — high impact, low effort)

1. **Implement confidence-threshold gating for voice dispatch** — Vosk confidence is captured but discarded; low-confidence single-word commands can still trigger irreversible actions. *Design decision required:* determine threshold value (suggested: 0.6 default, configurable per-intent), decide if single-word brevity phrases need a higher bar, define the fallback behavior when confidence is below threshold (reject silently, ask for repeat, or route to AI lane).
2. **Return HTTP 503 from `/health` when `ready: false`** — enables health-check-based orchestration instead of status-body parsing
3. **Enforce role rejection on main WebSocket** — `ws_inbound.rs:155` sets `rio_connected` flag for "rio" role but does not reject connections with other roles; audio WS properly enforces this
4. **Add speech and audio subsystems to `/health`** — health data exists in `/v1/state` but is not wired into the main readiness surface
5. **Fix the placeholder clone URL in `docs/getting-started.md`** — the first repository setup command is still broken

### Urgent (days)

1. **Add retry/restart to VAICOM listeners** — single socket error on `recv_from()` kills VAICOM permanently for the entire session; implement exponential backoff + respawn
2. **Add task supervision for critical tokio::spawn tasks** — `watch_process_status`, `watch_world_model`, `watch_audio_health` all use fire-and-forget spawn with no restart; a single panic silently kills monitoring
3. **Document or fix VAICOM event listener 0.0.0.0 binding** — `events.rs:18` binds to all interfaces while state listener uses 127.0.0.1; this asymmetry needs an ADR justification or a fix
4. **Add passive degradation notifications for VR pilots** — rated HIGH severity in Usability but not previously in Priority Actions; VR pilot won't see desktop status when services fail
5. **Make desktop Playwright failures merge-blocking** — current `continue-on-error: true` limits the value of the E2E job
6. **Add Cargo release profile** — `lto = "thin"`, `codegen-units = 1`, `strip = "symbols"`
7. **Unify version numbers** — `workspace.package.version` + sync check; all crates still independently declare `0.1.0`
8. **Create release CI workflow** — `cargo tauri build` + packaged artifact verification + GitHub Releases
9. **Add `kiki-dcs` entry documentation** — only crate without README.md or src/README.md
10. **Create `contracts/README.md`** — 28 schemas and 41 data files with no navigation document

### This Sprint (small items)

1. **Add timing instrumentation to VR full_render()** — 16MB memset + Direct2D with zero timing under hard real-time constraint
2. **Add Dependabot / Renovate** — 810 transitive Cargo dependencies with no automated update mechanism
3. **Add safety classification to intent definitions** — tag intents with `safety_level` (info/action/destructive) to enable tiered confirmation
4. **Decide whether high-consequence Jester/DCS actions need confirmation or cooldowns** — today those command paths have neither
5. **Create unified dev startup script** — reduce three-terminal friction
6. **Audit unsafe blocks in kiki-vr-compositor** — `shmem.rs` and `atlas.rs` contain unsafe FFI code with inline safety comments but no formal audit; add `// SAFETY:` annotations per Rust convention
7. **Add kiki-headless basic tests** — production entry point with zero test coverage

### This Sprint (major rework — needs design brief first)

8. **Extract `kiki-world-model` from `kiki-api`** — unblocks multi-aircraft support and cleaner API testing (30 kiki-dcs imports to decouple). *Requires:* target crate boundary definition, migration plan for world_model/ modules, test strategy.
9. **Generalize telemetry pipeline** — `AircraftTelemetry` trait replacing `F14Telemetry`. *Requires:* trait surface design, migration path for 40+ F14Telemetry references.
10. **Create provider interface for AI voice** — reduce xAI vendor lock-in. *Requires:* trait definition, abstraction boundary for xAI-specific behavior.
11. **Add Rio process crash detection + auto-restart**

### Planned

- Release packaging, distribution, and version-governance work remain Planned at the roadmap level.
- Unstructured `log` crate → `tracing` migration and OTEL export remain long-term observability goals.

---

## Critic Review Notes

This assessment was subjected to a 4-agent adversarial review after the initial zero-base analysis. The following corrections were applied:

### Factual Corrections

| Claim | Initial | Corrected | Source |
|-------|---------|-----------|--------|
| Median score | 3.8 | 4.0 (sorted 7th of 13) | Structural critic |
| Floor perspectives | Included Expandability (3.2) | Only CI/CD, RT Budget, Voice Safety at floor | Structural critic |
| kiki-dcs imports in kiki-api | 27 | 30 | Fact-checker |
| Intent count | 205 | 247 (225 common + 22 F-14) | Fact-checker |

### Rating Corrections (8 of 13 adjusted)

| Perspective | Initial Draft | Post-Critic | Reason |
|---|---|---|---|
| Architecture | 4.3 | 4.1 | "Highest-risk tech debt" being an architectural coupling contradicts near-exemplary score |
| Testability | 4.4 | 4.2 | ~50 unwraps in runtime paths, advisory-only E2E, zero headless tests |
| CI/CD | 3.0 | 2.8 | LFS is repository hygiene, not CD capability; zero release automation = below 3.0 |
| Resilience | 3.8 | 3.5 | Flat supervision is a systemic gap, not a localized one; VAICOM permanent death is critical |
| Observability | 4.0 | 3.9 | 42 ad-hoc console.error/warn, no structured tracing (log crate only) |
| Security | 4.1 | 4.0 | Main WS does not reject non-rio roles; VAICOM event listener binds 0.0.0.0 undocumented |
| Voice Safety | 3.0 | 2.6 | Equal-weighted sub-rating average masked that safety-critical dimensions scored 1/5 and 2/5 |
| Usability | 4.2 | 4.0 | Broken getting-started URL and 3-terminal dev startup contradict "exceeds expectations" |

### Risks Identified by Critics (not in original analysis)

| Risk | Severity | Category |
|------|----------|----------|
| Unsafe blocks in kiki-vr-compositor (shmem.rs, atlas.rs) — unaudited FFI | MEDIUM | Security |
| VAICOM event listener binds 0.0.0.0 while state listener uses 127.0.0.1 — undocumented asymmetry | MEDIUM | Security |
| `Result<T, String>` error types in patcher elevation-critical code — poor error chain context | MEDIUM | Code Quality |
| 810 transitive Cargo dependencies with no automated update mechanism | MEDIUM | Supply Chain |
| Mutex poison recovery patterns silently ignore potential corruption | MEDIUM | Resilience |
| Hardcoded timeout/buffer values without design justification | LOW | Performance |
| Vosk model load synchronous blocking without timeout or progress indication | HIGH | Performance / UX |

### Bias Observations

- **Optimistic framing:** The initial draft consistently led with wins and followed with gaps. The critic team observed 14 "NEW" tags creating celebratory tone that can overshadow persistent structural problems.
- **"Accepted" normalization:** Security issue #6 labeled "ACCEPTED DESIGN" without documenting who accepted it, what threat model was evaluated, or what boundary conditions apply.
- **Consequence masking:** Voice Safety's equal-weighted sub-rating average (3.0) masked that the two most safety-critical dimensions scored 1/5 and 2/5. The corrected consequence-weighted score (2.6) better reflects the actual risk posture.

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
- **Priority Actions are ordered by risk-adjusted impact** — items 1–4 are single-session fixes that eliminate the most severe findings.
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
- [Documentation Standard (AFDS v2)](guidelines/documentation-standard.md)
- [CI Pipeline Architecture](ci/pipeline-architecture.md)
- [Operational Infrastructure Maturity Roadmap](roadmap/operational-infrastructure-maturity.md)
- [Release and Distribution Pipeline Roadmap](roadmap/release-and-distribution-pipeline.md)
- [PR Guideline](guidelines/pr-guideline.md)
- [Workspace Logging Convention (ADR-010)](adr/adr-010-workspace-logging-convention.md)
- [IPC Auth Token (ADR-011)](adr/adr-011-ipc-auth-token.md)
- [CORS Middleware (ADR-012)](adr/adr-012-cors-middleware.md)
- [Dedicated Audio WebSocket (ADR-013)](adr/adr-013-dedicated-audio-websocket.md)
- [VR SHM Multi-Reader Protocol (ADR-014)](adr/adr-014-vr-overlay-shm-multi-reader-protocol.md)

---

## Change Log

### Rating Movements Since Prior Baseline

| Perspective | Prior | Current | Δ | Notes |
|-------------|-------|---------|---|-------|
| Architecture | 4.0 | 4.1 | +0.1 | Audio WS, patcher, SHM v4, instrument panel, Indicated<T>; constrained by API-WorldModel coupling |
| Expandability | 3.0 | 3.2 | +0.2 | Instrument panel tagged enum, gauge LUTs, 2 coupling points resolved |
| Resilience | 3.7 | 3.5 | **-0.2** | Critic-corrected: flat supervision model is systemic, not localized; VAICOM permanent-death previously underweighted |
| Observability | 4.0 | 3.9 | -0.1 | Critic-corrected: 42 ad-hoc console.error/warn, no structured tracing |
| Security | 3.9 | 4.0 | +0.1 | Patcher privilege minimization; offset by main WS role enforcement gap |
| Voice Safety | 3.0 | 2.6 | **-0.4** | Critic-corrected: consequence-weighted sub-ratings; 1/5 confidence gating demands higher weight |
| Traceability | 4.6 | 4.7 | +0.1 | +2 ADRs (013, 014), 4 tech debt items retired, roadmap/debt codebase validation |
| Usability | 4.1 | 4.0 | -0.1 | Critic-corrected: broken getting-started, 3-terminal dev, passive degradation gap |

### Stable Ratings Since Prior Baseline

- Testability: 4.2 / 5 (critic-corrected from initial 4.4 draft; prior was also 4.2)
- CI/CD & Release: 2.8 / 5 (critic-corrected from initial 3.0 draft; prior was also 2.8)
- Performance & Latency: 3.4 / 5
- Real-time Budget Compliance: 3.0 / 5
- Roles & Responsibilities: 4.2 / 5

### Commits Since Baseline

11 commits from `d928a0a` to `494f8c6`:

| Commit | Summary | Tiers Affected |
|--------|---------|----------------|
| `494f8c6` | feat(core): add Indicated<T> newtype for cockpit instrument provenance (#54) | 1, 2, 6 |
| `c1b3b51` | chore(docs): validate roadmap and tech debt against codebase (#53) | 7 |
| `366bdff` | fix(ci): restore hydrate-lfs job for LFS-consuming CI jobs (#52) | 2 |
| `543766d` | chore: simplify gitattributes with global extension LFS patterns | 2 |
| `1cd7eb3` | chore: migrate remaining binary assets to git-lfs | 2 |
| `0a0f967` | chore: add git-lfs tracking patterns for binary assets | 2 |
| `c93c0ea` | feat(dcs-bios): extract F-14 instrument panel with gauge LUTs (#51) | 1, 2, 6 |
| `961d20d` | feat(vr): roll out shm protocol v4 consumers (#50) | 1, 2, 3, 7 |
| `1dc81eb` | refactor(patcher): migrate DCS patching into transactional dcs-patcher (#49) | 1, 2, 5, 8 |
| `f57ea1a` | feat(runtime,rio): dedicated audio WebSocket on :7202 (#48) | 1, 2, 3, 5 |
| `da8883d` | docs: refresh project maturity profile | 7 |

### Delivered Changes Since Prior Baseline

- ~~**Dedicated audio WebSocket on :7202**~~ — Done (PR #48; ADR-013, role enforcement, single-connection guard, head-of-line blocking eliminated)
- ~~**Transactional dcs-patcher**~~ — Done (PR #49; replaces kiki-elevated-helper, atomic persistence, privilege minimization, symlink rejection, 7-state diagnostics)
- ~~**VR SHM v4 consumer rollout**~~ — Done (PR #50; ADR-014, four-slot coherent-frame protocol, Rust+C ABI+OpenXR C++ consumer, shmem_smoke in CI)
- ~~**F-14 instrument panel extraction**~~ — Done (PR #51; InstrumentPanel tagged enum, gauge LUTs with piecewise-linear interpolation, source separation)
- ~~**LFS migration**~~ — Done (#52; 66 binary files, global extension patterns, hydrate-lfs CI job)
- ~~**Roadmap and tech debt codebase validation**~~ — Done (#53; 4 debt items retired, stale claims corrected)
- ~~**Indicated<T> newtype**~~ — Done (#54; zero-cost provenance wrapper, 13 tests, serde-transparent, no Deref/From/arithmetic)
