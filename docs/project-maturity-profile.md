# Kiki Project Maturity Profile

> **Status:** Fourth assessment
> **Date:** 2026-03-22
> **Commit:** `57b2c8d` (docs: tighten debt policy and refresh roadmap docs)
> **Prior baseline:** `bbde7e3` (2026-03-21) — [diff: 9 commits](#commits-since-baseline)
> **Method:** Targeted refresh of all 13 perspectives against the current repository state, grounded in current source code, documentation, workflows, configuration, and git-history evidence. Unchanged narratives were retained where no material repo change was found since the prior assessment. Ratings use simple unweighted average for the composite. See [Rating Scale](#rating-scale) for anchor definitions and the Confidence column for evidence basis.
> **Scope:** Full repository — 11 Rust crates, Tauri desktop app, Rio (rio/), VR overlay, contracts, CI, docs
> **Caveat:** Quantitative claims (line counts, test counts) reflect the codebase at the commit above and decay with each subsequent commit. Re-run to refresh.

---

## Executive Summary

| Tier | Perspective | Rating | Δ | Confidence | Verdict |
|------|------------|--------|---|------------|---------|
| **1. Design Quality** | Architecture | 4.0 / 5 | +0.1 | HIGH | Desktop dependency surface narrowed and workspace deps centralized; API-WorldModel coupling unchanged |
| | Expandability | 3.0 / 5 | — | HIGH | Upper layers stay data-driven; telemetry and AI provider paths remain F-14/xAI-locked |
| **2. Verification & Delivery** | Testability | 4.1 / 5 | +0.2 | HIGH | 1,604 Rust + ~1,337 TS assertions; desktop codegen, error-contract tests, and Playwright coverage closed key gaps |
| | CI/CD & Release | 2.8 / 5 | +0.3 | HIGH | Validation CI is stronger with desktop E2E and wider codegen drift checks; release automation is still absent |
| **3. Runtime Operations** | Resilience | 3.4 / 5 | +0.2 | MEDIUM | Desktop failure containment improved materially; core restart and recovery gaps remain |
| | Observability | 3.8 / 5 | +0.3 | HIGH | Frontend crash logging and richer rio error logs landed; `/health` still omits speech and audio |
| **4. Real-time & Performance** | Performance & Latency | 3.0 / 5 | — | MEDIUM | Audio capture pipeline solid; VR render untimed, mixer locks in callback |
| | Real-time Budget Compliance | 3.0 / 5 | — | MEDIUM | Speech finalization budget enforced; 4 of 5 paths still uninstrumented |
| **5. Security** | Security | 3.9 / 5 | +0.9 | HIGH | Loopback + auth + CORS + restrictive CSP close all prior HIGH findings on the local IPC surface |
| **6. Domain & Safety** | Voice Accuracy & Safety | 3.0 / 5 | — | MEDIUM | 205-intent grammar fully reachable; confidence score is still captured but never gated |
| **7. Governance** | Traceability | 4.6 / 5 | — | HIGH | ADR, debt, and roadmap indices are aligned again after the docs refresh |
| | Roles & Responsibilities | 4.1 / 5 | — | HIGH | Process guidance remains strong; 4 crates still lack crate-level READMEs |
| **8. Experience** | Usability | 4.0 / 5 | +0.5 | HIGH | Root + per-view error boundaries remove the desktop white-screen failure mode |

**Composite: 3.6 / 5** (unweighted average of 13 perspectives; was 3.4)
- Median: 3.8 | Floor: 2.8 (CI/CD & Release)
- Score distribution: 12 of 13 perspectives >= 3.0; 1 perspective below 3.0 (CI/CD)
- Critical-risk perspectives: CI/CD (2.8 — zero release automation), Voice Safety (3.0 — confidence score not gated)
- Largest single movement: Security +0.9 (CSP + CORS close the last HIGH findings); second-largest: Usability +0.5 (root + per-view error boundaries)

---

## Tier 1: Design Quality

### Architecture (4.0 / 5)

**Strengths:**
- Compile-enforced crate layering: `kiki-core` has zero workspace dependencies (verified in Cargo.toml). The invariant "core never depends on runtime" is documented in 3 places and enforced by the dependency graph.
- Contract-first design with 29 JSON schemas plus 30+ data definition files in `contracts/`, runtime schema validation on both sides, and generated outputs for Rust plus both TypeScript consumers (`rio/` and `desktop/`).
- Two-lane model (Local Lane deterministic/offline vs AI Lane cloud/best-effort) cleanly separates safety-critical and best-effort paths.
- Clean dependency DAG: Leaves -> Domain -> Runtime -> Entry Points, acyclic, with `cfg(windows)` gating for VR.
- Structured logging infrastructure across both Rust and TypeScript with proper timestamps, levels, and module context (ADR-010).
- `kiki-runtime` re-exports runtime-facing types and helpers (`src/lib.rs`), allowing `kiki-desktop` to shrink from 7 internal crate dependencies to 3 (`kiki-runtime`, `kiki-tools`, and Windows-only `kiki-vr`).
- 17 shared dependencies are centralized in `[workspace.dependencies]`, reducing manifest drift and making cross-crate upgrades explicit.
- Remaining stdout/stderr calls are concentrated in build scripts, preview tooling, CLI/live-test utilities, EventLogger fallback paths, and test/checkpoint helpers rather than the main runtime path.
- `kiki-desktop` depends on `kiki-runtime` instead of pulling `kiki-core`, `kiki-speech`, `kiki-api`, and `kiki-dcs` directly.

**Key Risks:**
- **API-WorldModel coupling** (highest-risk tech debt): `kiki-api` imports `kiki-dcs` internals (`F14Telemetry`, `VaicomState`, `Recipient` — 81 references across 8 files), blocking clean multi-aircraft support and independent API testing.
- **Telemetry/provider hard locks remain outside the current cleanup wave:** `F14Telemetry`, the ingest coordinator, and the concrete `XaiRealtimeClient` still block clean multi-aircraft and multi-provider evolution.

### Expandability (3.0 / 5)

**What's data-driven (ready for extension):**
- Intent catalog — filesystem-scanned `contracts/intents/`, zero code changes to add new intents
- Aircraft definition schema — `contracts/aircraft/{id}/` with validated JSON
- Speech backend trait — `RecognizerBackend` is well-designed with 5 async methods
- VR DND phases — `Vec<String>` configurable via JSON

**What's hardcoded (blocks multi-aircraft/multi-provider):**

| Component | Coupling | Effort to Generalize |
|-----------|----------|---------------------|
| DCS-BIOS telemetry | `F14Telemetry` with 48 hardcoded control IDs | Major rework |
| Ingest coordinator | Directly coupled to `F14Telemetry` | Major rework |
| Aircraft definition loader | `include_str!` + `LazyLock` for F-14 only | Small code change |
| AI voice provider | `XaiRealtimeClient` concrete class, no interface | Medium rework |
| xAI tool catalog | 12 of 245+ intents hardcoded | Small fix |
| Rule engine | 2 hardcoded if-statements | Medium rework |
| System prompt | F-14 hardcoded string | Small fix |

All 7 coupling points remain active constraints, and the roadmap still places them as Planned work.

---

## Tier 2: Verification & Delivery

### Testability (4.1 / 5)

**Coverage:**
- 1,604 Rust `#[test]` functions across workspace crates and test modules
- ~1,337 TypeScript test assertions (`expect()` calls) across unit and e2e layers in `rio/` and `desktop/`
- 9 desktop Playwright specs now exercise navigation, services, state viewer, settings, VR overlay, audio/PTT, and CSP smoke on a Windows self-hosted runner
- Binary wire contract fixtures consumed by both Rust and TypeScript — exemplary cross-language pattern
- Cross-language unified-state fixture test validates Rust → HTTP → TS serialization path
- Contract codegen drift checks now cover `desktop/src/contracts/generated-types.ts` alongside the existing Rust and rio outputs
- Hardware isolation via feature flags (`audio-hardware`, `gamepad`, `vosk-recognition`), `HeadlessAtlasRenderer` for VR, `VaicomMockServer` for DCS

**Remaining Gaps:**

| Gap | Severity |
|-----|----------|
| `kiki-elevated-helper` — zero tests, excluded from CI | MEDIUM |
| `kiki-headless` — zero tests | MEDIUM |
| Desktop Playwright coverage is advisory, not merge-blocking | MEDIUM |

### CI/CD & Release (2.8 / 5)

**What exists (validation CI — stronger):**
- 6 CI jobs: style, rust (Windows, self-hosted), typescript-tests, contract-validation, e2e, desktop-ipc-boundary
- 3 docs jobs: link-check, markdown-lint, validate-docs
- Dependency auditing inlined: `cargo audit` in rust job (`ci.yml:103–107`), `npm audit --audit-level=moderate` in typescript-tests job (`ci.yml:203`)
- Cross-language fixture artifact flow — Rust job uploads fixture, contract-validation job downloads and tests
- Contract codegen drift detection now covers Rust, rio, and desktop outputs via `scripts/codegen/index.js --check`
- Desktop Playwright job runs on a self-hosted Windows runner and covers real Tauri UI flows plus CSP smoke
- Pre-commit hooks: fmt, clippy, lint-staged, doc validation, IPC boundary check, conventional commits
- Eliminated Rust cache restore/save on self-hosted runner — persistent `target/` with 10 GB ceiling and `cargo clean` pruning replaces GitHub Actions cache round-trips
- LFS cache retained; Cargo target cache remains intentionally local on the self-hosted runner

**What doesn't exist (release pipeline — zero):**

| Item | Status |
|------|--------|
| Release CI workflow | Not started |
| `cargo tauri build` exercised in CI | Not started |
| Vosk DLLs / native speech assets validated in bundle outputs | Not started |
| Cargo release profile (LTO, strip, codegen-units) | Not started |
| Version number unification (`workspace.package.version` or equivalent) | Not started |
| Code signing | Not started |
| CHANGELOG.md | Not started |
| Dependabot / Renovate | Not started |

---

## Tier 3: Runtime Operations

### Resilience (3.4 / 5)

**Failure Mode Summary:**

| Source | Failure Behavior | Recovery | Rating |
|--------|-----------------|----------|--------|
| DCS-BIOS UDP | Loops on error, 2s staleness detection | Automatic (UDP connectionless) | 4/5 |
| VAICOM UDP | **Listener dies permanently on socket error** | None — session-permanent loss | 3/5 |
| DCS Lua TCP | Reconnect loop with 2s retry | Automatic | 4/5 |
| Rio (rio) | Local Lane continues independently | Manual restart only, no crash detection | 3.5/5 |
| Desktop UI render | Root + per-view error boundaries contain render failures | Retry for view crashes, Reload for root crash | 4/5 |
| Audio device | Error callback sets flag (capture only) | No hot-unplug recovery, no catch_unwind | 2/5 |
| VR headset | Bridge=None graceful degradation | Consumer disappearance detected but informational only | 4/5 |

**Supervision model is flat**: Fire-and-forget `tokio::spawn` with no restart. Proper `Drop` cleanup and orphan prevention (Job Objects/process groups), but no health polling or auto-restart for any component.

**Backpressure is consistently non-blocking**: All channels use `try_send` with drop policies. Audio drop counters are surfaced in `AudioHealthSnapshot` and `SessionMetrics`. Non-audio drop metrics are logged only, not machine-queryable.

Desktop-side failure containment includes a root `<ErrorBoundary>`, 12 per-view boundaries, typed `CommandError` normalization on the frontend, and rio error-preserving logging. Core runtime recovery gaps remain: VAICOM listeners still have no restart path, audio device hot-unplug still lacks recovery, and `/health` still returns HTTP 200 even when `ready: false`.

### Observability (3.8 / 5)

**Logging posture (current):**

- Main runtime-path stdout/stderr migration is effectively complete. Current targeted search shows remaining `println!/eprintln!` concentrated in build scripts, preview tooling, CLI/live-test utilities, EventLogger fallback paths, smoke-test skip paths, and test/checkpoint helpers rather than normal runtime services.
- rio no longer has bare `catch {}` blocks; the five previously silent sites now log `{ err }` through pino's error serializer.
- Desktop render failures are forwarded to Rust via `log_frontend_error`, which truncates and records the message plus component stack in structured logs.
- Desktop UI code still contains ad hoc `console.error` / `console.warn` calls in local catch paths, so frontend diagnostics are improved but not yet unified under a single logger abstraction.

**Health endpoint (operational semantics):**

`GET /health` now returns per-subsystem liveness with real-time staleness:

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
    "agent":        { "connected": true,  "stale": false, "epoch": 0 }
  }
}
```

- **Readiness:** `ready = agent_connected && (dcsBios || dcsLua || vaicomState || vaicomEvents)` (`server.rs:212–216`)
- **Staleness:** Computed per-request via `Instant::elapsed() > 2s` (`world_model_types.rs:40–44`) — not cached, not stale itself
- **HTTP status:** Always 200, even when `ready: false` — cannot drive status-code-based health probes
- **Auth:** `/health` is exempt from Bearer auth (public route, `server.rs:168`)
- **CORS:** deny-all `CorsLayer::new()` wraps the router outermost, blocking browser cross-origin access to `/v1/*` while leaving non-browser callers unaffected
- **Not covered:** Speech engine and audio subsystem health are not exposed in `/health` (available only through desktop Tauri events)
- **Tests:** 6 dedicated tests with real `WorldModel` harness (`server.rs:1074–1227`): subsystem field presence, ready=true, ready=false (agent off), ready=false (no sources), stale detection, auth bypass

**What does work well:**
- SSE streaming infrastructure (`/v1/stream`) with multi-lane, versioned frames, ring buffer replay, and `Last-Event-ID` resume — strongest observability surface
- `SessionMetrics` captures per-session duration, outcome, drop counters, latency, grammar swap success
- `AudioHealthSnapshot` tracks capture state, RMS, drop counters at 3 pipeline layers
- Frontend crash logging now reaches the Rust log stream instead of stopping at the browser console
- CLI diagnostic tooling (`kiki-cli doctor/trace/replay/monitor/status`) is feature-rich

**What's missing:** No aggregate metrics, no metric export (Prometheus/OTel), no span-based tracing, no cross-process correlation, no error aggregation, no session log retention policy. Speech and audio not in `/health`.

---

## Tier 4: Real-time & Performance

### Performance & Latency (3.0 / 5)

**Well-designed:**
- Audio capture pipeline: lock-free SPSC ring, allocation-free CPAL callback, atomic RMS
- Speech session metrics with `LATENCY_BUDGET_MS=200` and `LATENCY_CRITICAL_MS=500` thresholds
- Backpressure: consistent `try_send` + drop counters across all channels
- Dual resampling (48kHz -> 24kHz for Vosk, 48kHz -> 16kHz for WS) with pre-allocated rubato buffers

**Critical concerns:**

| Issue | Constraint | Status |
|-------|-----------|--------|
| Audio output mixer: 3 `parking_lot::Mutex::lock()` per frame in CPAL callback | Hard real-time (must not block) | RISK — glitches under contention |
| VR atlas render: 2048x2048 BGRA clear + CPU rasterize + 16MB memcpy | <16ms (60fps) | UNMEASURED — settings-update rebuild is timed, but per-frame render cost is not |
| UDP telemetry: 2 write locks per DCS-BIOS packet | <2ms per packet | UNMEASURED |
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

Speech finalization is the only path with active timing and budget enforcement: `release.rs:151–166` compares measured `total_ms` against both `LATENCY_BUDGET_MS` (triggers `log::warn!`) and `LATENCY_CRITICAL_MS` (triggers `log::error!`), and `ux_events.rs:159–163` computes `latencyBudgetExceeded` from the same constant.

**Measurement Coverage:**
- 1/5 paths timed and budget-enforced (speech finalization — was timed but not enforced)
- 2/5 have drop counters (audio input/output channels)
- 3/5 have no instrumentation at all

**Mixer output callback:** 3 mutex locks per frame with no contention detection or `try_lock` fallback. Under contention, this blocks the OS audio thread and produces audible glitches.

**VR full_render():** 16MB memset + Direct2D rendering with no timing, no frame-skip, no degradation path. If rendering exceeds the 16ms frame budget, there is no mechanism to detect or adapt.

---

## Tier 5: Security (3.9 / 5)

**Issue Tracker:**

| # | Issue | Severity | Status | Evidence |
|---|-------|----------|--------|----------|
| 1 | ~~Node WS servers bind to `0.0.0.0`~~ | ~~CRITICAL~~ | **FIXED** (PR #32) | `resolveBindHost()` defaults to `127.0.0.1` (`bind.ts:22`); 12 tests in `bind.test.ts` |
| 2 | ~~No authentication on any IPC endpoint~~ | ~~HIGH~~ | **FIXED** (PR #35, ADR-011) | Bearer auth on HTTP `/v1/*`, handshake auth on WS, query-param auth on Audio WS; `/health` exempt |
| 3 | ~~Tauri CSP explicitly disabled (`"csp": null`)~~ | ~~HIGH~~ | **FIXED** (PR #37) | `crates/kiki-desktop/tauri.conf.json:23` now sets a restrictive CSP |
| 4 | ~~No CORS on HTTP API~~ | ~~HIGH~~ | **FIXED** (PR #38, ADR-012) | `CorsLayer::new()` wraps the merged router in `crates/kiki-api/src/server.rs:193` |
| 5 | ~~No `cargo audit` / `npm audit` in CI~~ | ~~HIGH~~ | **FIXED** (PR #33) | Inlined into rust and typescript CI jobs |
| 6 | IPC auth optional when no data dir is configured | MEDIUM | ACCEPTED DESIGN | Token enforcement still depends on token availability; development mode intentionally allows no-token startup |
| 7 | Token file permissions race | LOW | OPEN | `ipc_token.rs:63–69`; tracked in `docs/tech-debt/ipc-token-file-permissions-race.md` |
| 8 | WS handshake role enforcement | LOW | OPEN | `ws_inbound.rs:155`; tracked in `docs/tech-debt/ws-handshake-role-enforcement.md` |

**What changed (PRs #37, #38 on top of PRs #32, #35):**

*Loopback binding + IPC auth (PRs #32, #35):* WS servers and the HTTP API already defaulted to `127.0.0.1` and enforced startup-generated auth tokens on all IPC endpoints except `/health`.

*Restrictive CSP (PR #37):* The desktop Tauri app now ships a real policy instead of `csp: null`: `default-src 'self'`, explicit `connect-src 'self' ipc: http://ipc.localhost`, `object-src 'none'`, `base-uri 'self'`, and `frame-ancestors 'none'`, with `style-src 'unsafe-inline'` retained for the current frontend stack.

*Deny-all CORS (PR #38 / ADR-012):* `tower_http::cors::CorsLayer::new()` now wraps the merged router outermost. That blocks browser-based cross-origin access to the localhost API, including the dangerous development-mode case where auth is disabled because no token is configured. ADR-012 documents the layer ordering and preflight rationale.

Together, these changes close the last HIGH findings from the prior assessment.

**Auth coverage:**

| Endpoint | Protocol | Auth Mechanism |
|----------|----------|----------------|
| `/health` | HTTP | Exempt (readiness probe) |
| `/v1/*` (state, stream, command, etc.) | HTTP | `Authorization: Bearer <token>` (`server.rs:238–268`) |
| Core WS (agent) | WS | `auth_token` in handshake envelope (`ws_inbound.rs:125`) |
| rio Agent WS | WS | `auth_token` in handshake (`ws.ts:113–139`) |
| Audio WS | WS | `?token=<value>` query param (`audio-ws.ts:120–143`) |

**Remaining open issues:** The intentional no-token dev path, the token file permissions race, and missing WS handshake role validation are now the main residual items. There are no remaining HIGH findings on the current local IPC surface.

**Positive patterns (still in place):** Schema validation at API boundary, version handshake on WebSocket, secret masking in UI, no shell injection (Command::new with explicit args), .gitignore excludes .env files, API keys loaded from environment (not hardcoded).

---

## Tier 6: Domain & Safety

### Voice Accuracy & Safety (3.0 / 5)

**CRITICAL finding:** Vosk confidence score is captured in `RecognitionOutcome::Intent.confidence` but **NEVER used for dispatch gating** — `dispatch_tool_request` at `dispatch.rs:40–64` accepts no confidence parameter. Any recognized word, regardless of confidence, proceeds to dispatch.

**Grammar coverage:** 205 unique intents, all reachable via Fast Lane Vosk grammar. Vocab validation is automated through the contract pipeline.

**Misrecognition risk:** ~30 single-word brevity phrases (`ball`, `clara`, `chaff`, `ecm`, etc.) can trigger from a single recognized word with no extra confirmation step. Combined with the absent confidence gating, ambient cockpit noise matching a brevity word could trigger an unintended command.

**No undo/cancel mechanism** for dispatched commands, including irreversible ones (Jester eject).

**Strong positives:**
- Ambiguous recipient detection is well-implemented
- Radio gating via ADR-007 prevents cross-frequency dispatch
- Channel assignment per ADR-006 ensures correct routing
- GroundCrew requires explicit addressing prefix, reducing false positives
- Cooldown enforcement exists at `tool_bridge.rs:143–151` but scope is hardcoded, not catalog-driven

**Gaps:**
- Radio realism modes are specified in documentation but have zero implementation
- No safety classification on intent definitions (info vs action vs destructive)
- Cooldown scope is hardcoded for specific intents, not catalog-wide

**Sub-ratings:**

| Aspect | Rating | Notes |
|--------|--------|-------|
| Grammar Coverage | 4 / 5 | 205 intents, automated validation |
| Confidence Handling | 1 / 5 | Captured, never used — dead code path |
| Misrecognition Consequences | 2 / 5 | Single-word triggers, no undo, irreversible commands |
| Ambiguity Handling | 4 / 5 | Well-implemented multi-recipient detection |
| Safety Boundaries | 3 / 5 | Radio gating exists, no command-level safety tiers |
| Callsign Safety | 4 / 5 | Explicit addressing for GroundCrew, ADR-governed |

---

## Tier 7: Governance

### Traceability (4.6 / 5)

- **Tech debt register: 4.3/5** — individual debt docs are strong, the register is now active-only and priority-based, and resolved debt is being retired into owning docs rather than preserved as a resolved-debt archive
- **ADRs: 4.8/5** — 8 ADRs, including ADR-012 on CORS middleware, with good context/rationale. ADR back-references remain selective rather than systematic.
- **Roadmap: 4.4/5** — overall structure remains strong and the top-level summaries now match current CI and debt state, but roadmap docs still need periodic repo-state audits so quantified gaps do not drift again.
- **Commits: 4.5/5** — 100% conventional commit compliance, enforced by hooks
- **Contract chain: 4.7/5** — CI-enforced codegen drift now spans Rust, rio, and desktop outputs
- **Specs: 4.0/5** — Good spec-to-contract links. No testable acceptance criteria (qualitative, not quantitative).

### Roles & Responsibilities (4.1 / 5)

- **Documentation governance is exceptional**: AFDS v2 standard (683 lines), 4 templates, PR triggers, review gates
- **PR guideline remains a strong contributor asset:** `pr-guideline.md` is a 348-line document covering title format, description rules, template sections, writing guidance with good/bad examples, and a pre-merge checklist
- **Boundary documentation is strong**: Core-Runtime invariant in 3 places, Rio has 4 strict rules with verification commands
- **7/11 crates have documented purpose**. Gaps: `kiki-core`, `kiki-dcs`, `kiki-desktop`, and `kiki-elevated-helper` still lack crate-level READMEs
- **No `contracts/README.md`** defining schema naming, versioning, or addition process
- **No port allocation table** for active ports

---

## Tier 8: Experience

### Usability (4.0 / 5)

**Strengths:**
- VR overlay: 3x3 zone grid, DND flight-phase gating, 3 themes, 4 profiles, accessibility options, desktop zone visualizer
- Fast Lane / Smart Lane interaction model is well-designed for in-cockpit VR use
- `LaunchReadinessView` is a comprehensive pre-flight checklist with clickable navigation
- Toast notification system with severity-appropriate durations and ARIA roles
- CLI tools have exemplary documentation with safety mechanisms
- A root crash page plus 12 view-scoped error boundaries mean a render failure no longer white-screens the entire desktop app
- Structured desktop command errors are normalized in `desktop/src/core/invoke.ts`, making frontend error handling consistent and testable
- The desktop has a Playwright harness with 9 specs covering navigation, services, state viewer, settings, VR overlay, audio/PTT, and CSP smoke

**Remaining Critical Gaps:**

| Gap | Severity | Impact |
|-----|----------|--------|
| Three-terminal dev startup | HIGH | No unified dev script; error-prone onboarding |
| Passive degradation notifications | HIGH | VR pilot won't see desktop status when services fail |
| Placeholder clone URL in getting-started.md | MEDIUM | First repository setup command is still wrong (`git clone https://github.com/your-org/kiki.git`) |
| No end-user installation guide | MEDIUM | All docs assume developer audience |

Desktop UX and failure handling are stronger than onboarding and operator-notification flows, which remain the main gaps.

---

## Maturity Radar

```mermaid
radar-beta
  title Kiki Maturity Radar
  axis arch["Architecture"], expand["Expandability"], test["Testability"]
  axis cicd["CI/CD"], resilience["Resilience"], observability["Observability"]
  axis perf["Performance"], rt["RT Budget"], security["Security"]
  axis voice["Voice Safety"], trace["Traceability"], rnr["Roles & Responsibilities"], usability["Usability"]

  curve current["Current"]{4.0, 3.0, 4.1, 2.8, 3.4, 3.8, 3.0, 3.0, 3.9, 3.0, 4.6, 4.1, 4.0}

  min 0
  max 5
  graticule polygon
  ticks 5
```

**Governance** remains the strongest zone, with Traceability at 4.6 and Roles & Responsibilities at 4.1. **CI/CD (2.8)** remains the sole perspective below 3.0 because release automation is still absent, while Security, Testability, and Usability form the next-strongest cluster.

---

## Priority Actions

### Immediate (hours — high impact, low effort)

1. **Implement confidence-threshold gating for voice dispatch** — Vosk confidence is captured but discarded; low-confidence single-word commands can still trigger irreversible actions
2. **Return HTTP 503 from `/health` when `ready: false`** — enables health-check-based orchestration instead of status-body parsing
3. **Fix the placeholder clone URL in `docs/getting-started.md`** — the first repository setup command is still broken
4. **Add speech and audio subsystems to `/health`** — health data exists elsewhere but is not wired into the main readiness surface

### Urgent (days)

1. **Add retry/restart to VAICOM listeners** — single socket error still kills VAICOM permanently
2. **Add Cargo release profile** — `lto = "thin"`, `codegen-units = 1`, `strip = "symbols"`
3. **Unify version numbers** — `workspace.package.version` + sync check; manifests still declare `0.1.0` independently
4. **Create release CI workflow** — `cargo tauri build` + packaged artifact verification + GitHub Releases
5. **Make desktop Playwright failures merge-blocking** — current `continue-on-error` limits the value of the new E2E job

### This Sprint

1. **Add timing instrumentation to VR full_render()** — 16MB memset + Direct2D with zero timing under hard real-time constraint
2. **Measure output mixer lock contention** — 3 mutex locks per frame in CPAL callback
3. **Add Dependabot / Renovate** — completes supply-chain security picture alongside cargo/npm audit
4. **Add safety classification to intent definitions** — tag intents with `safety_level` (info/action/destructive) to enable tiered confirmation
5. **Add cooldowns to Jester direct commands** — eject and countermeasure actions still lack a stronger confirmation/safety tier
6. **Extract `kiki-world-model` from `kiki-api`** — unblocks multi-aircraft support and cleaner API testing
7. **Generalize telemetry pipeline** — `AircraftTelemetry` trait replacing `F14Telemetry`
8. **Create unified dev startup script** — reduce three-terminal friction
9. **Create provider interface for AI voice** — reduce xAI vendor lock-in
10. **Add agent process crash detection + auto-restart**

### Planned

- Release packaging, distribution, and version-governance work remain Planned at the roadmap level even after the validation-CI improvements above.

---

## Rating Scale

| Rating | Meaning |
|--------|---------|
| 1 | Not addressed; blocking for any use |
| 2 | Partially addressed; has critical gaps requiring attention before production |
| 3 | Functional for current stage; has known gaps with mitigation paths |
| 4 | Strong; exceeds typical expectations for project maturity stage |
| 5 | Exemplary; could serve as a reference implementation |

**Note:** The composite score does not weight by consequence severity — interpret individual perspective scores in context. A 2.8 in CI/CD (missing automation) carries different risk than a 3.9 in Security (remaining concerns are mostly accepted low/medium debt).

**Confidence levels** indicate the evidence basis for each rating:
- **HIGH** — verified directly from source code, configuration, or tooling output
- **MEDIUM** — code-reviewed but not runtime-tested, or only partially measurable
- **LOW** — assessed from documentation or design intent only

## How to Use This Document

- **Repeat quarterly** to track maturity progression. Re-run the same 13 perspectives and compare ratings.
- **Tiers are independent** — a team can focus on one tier without reading the others.
- **Priority Actions are ordered by risk-adjusted impact** — items 1-3 are single-session fixes that eliminate the most severe findings.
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

---

## Change Log

### Rating Movements Since Prior Baseline

| Perspective | Prior | Current | Δ | Notes |
|-------------|-------|---------|---|-------|
| Architecture | 3.9 | 4.0 | +0.1 | Runtime re-exports and centralized workspace dependencies improved crate-boundary clarity |
| Testability | 3.9 | 4.1 | +0.2 | Desktop contract codegen, error-payload tests, and Playwright coverage closed key verification gaps |
| CI/CD & Release | 2.5 | 2.8 | +0.3 | Validation CI widened, but release automation remains absent |
| Resilience | 3.2 | 3.4 | +0.2 | Desktop render-failure containment improved materially |
| Observability | 3.5 | 3.8 | +0.3 | Frontend crash logging and richer rio error logging landed |
| Security | 3.0 | 3.9 | +0.9 | Loopback binding, IPC auth, CSP, CORS, and CI auditing closed prior HIGH findings |
| Traceability | 4.6 | 4.6 | — | Roadmap and tech-debt indices remain aligned after the latest docs refresh |
| Usability | 3.5 | 4.0 | +0.5 | Root and per-view error boundaries removed the desktop white-screen failure mode |

### Stable Ratings Since Prior Baseline

- Expandability: 3.0 / 5
- Performance & Latency: 3.0 / 5
- Real-time Budget Compliance: 3.0 / 5
- Voice Accuracy & Safety: 3.0 / 5
- Roles & Responsibilities: 4.1 / 5

### Commits Since Baseline

9 commits from `bbde7e3` to `57b2c8d`:

| Commit | Summary | Tiers Affected |
|--------|---------|----------------|
| `57b2c8d` | docs: tighten debt policy and refresh roadmap docs | 7 |
| `66546df` | fix(desktop,rio): resolve error-handling tech debt (#43) | 2, 3, 8 |
| `a280e21` | refactor(build): narrow desktop dependency surface via runtime re-exports (#42) | 1, 7 |
| `3f91f12` | feat(contracts): extend type codegen to desktop, strengthen unified-state schema (#41) | 1, 2, 7 |
| `94b9721` | refactor(build): centralize workspace dependencies (#40) | 1, 7 |
| `ff45c2b` | feat(logging): migrate remaining println/eprintln to log crate (#39) | 1, 3 |
| `daafdea` | build(api): update Cargo.lock for tower-http direct dependency | 5 |
| `9ac9381` | feat(api): add restrictive CORS middleware to HTTP API (#38) | 5, 7 |
| `035d67e` | fix(desktop): restrictive CSP, e2e fixes, and CI e2e job (#37) | 2, 5, 8 |

### Delivered Changes Since Prior Baseline

- ~~**Refresh roadmap docs and tighten tech-debt register policy**~~ — Done (`57b2c8d`; roadmap and tech-debt indices now reflect current active items and closeout rules)
- ~~**Set restrictive CSP in `tauri.conf.json`**~~ — Done (PR #37; restrictive CSP in `crates/kiki-desktop/tauri.conf.json`, plus `desktop/e2e/specs/csp-smoke.spec.ts`)
- ~~**Add desktop Playwright CI coverage**~~ — Done (PR #37; Windows self-hosted E2E job in `.github/workflows/ci.yml`, 9 current specs)
- ~~**Add CORS middleware to HTTP API**~~ — Done (PR #38, ADR-012; outermost `CorsLayer::new()` on the merged router)
- ~~**Migrate remaining runtime println/eprintln calls**~~ — Done (PR #39; remaining stdout/stderr is now concentrated in build/test/CLI/preview paths rather than main runtime services)
- ~~**Centralize workspace dependencies**~~ — Done (PR #40; 17 shared deps in root `[workspace.dependencies]`)
- ~~**Extend contract codegen to desktop and strengthen unified-state schema**~~ — Done (PR #41; generated desktop types + CI drift checks)
- ~~**Narrow desktop dependency surface**~~ — Done (PR #42; internal deps reduced from 7 to 3 via `kiki-runtime` re-exports)
- ~~**Resolve desktop/rio error-handling tech debt**~~ — Done (PR #43; root + 12 view boundaries, structured command errors, frontend crash logging, and rio bare-catch fixes)
