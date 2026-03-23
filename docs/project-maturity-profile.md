# Kiki Project Maturity Profile

> **Status:** Fifth assessment
> **Date:** 2026-03-23
> **Commit:** `d928a0a` (fix(runtime): resolve audio callback panic safety tech debt (#47))
> **Prior baseline:** `57b2c8d` (2026-03-22) — [diff: 4 commits](#commits-since-baseline)
> **Method:** Full refresh of all 13 perspectives against the current repository state, grounded in current source code, documentation, workflows, configuration, and git-history evidence. This pass focused especially on the runtime audio, Rio, and desktop-status changes introduced by commits #44-#47. Ratings use simple unweighted average for the composite. See [Rating Scale](#rating-scale) for anchor definitions and the Confidence column for evidence basis.
> **Scope:** Full repository — 11 Rust crates, Tauri desktop app, Rio (rio/), VR overlay, contracts, CI, docs
> **Caveat:** Quantitative claims (line counts, test counts) reflect the codebase at the commit above and decay with each subsequent commit. Re-run to refresh.

---

## Executive Summary

| Tier | Perspective | Rating | Δ | Confidence | Verdict |
|------|------------|--------|---|------------|---------|
| **1. Design Quality** | Architecture | 4.0 / 5 | — | HIGH | Rio rename was mostly semantic; API-WorldModel coupling and hard F-14/xAI locks remain |
| | Expandability | 3.0 / 5 | — | HIGH | Upper layers stay data-driven; telemetry and AI provider paths remain F-14/xAI-locked |
| **2. Verification & Delivery** | Testability | 4.2 / 5 | +0.1 | HIGH | ~1,707 Rust tests, ~1,377 TS `expect()` assertions, and stronger runtime/Rio regression coverage |
| | CI/CD & Release | 2.8 / 5 | — | HIGH | Validation CI is still solid, but Playwright remains advisory and release automation is still absent |
| **3. Runtime Operations** | Resilience | 3.7 / 5 | +0.3 | MEDIUM | Audio callback failures are now contained and observable; restart and hot-unplug recovery gaps remain |
| | Observability | 4.0 / 5 | +0.2 | HIGH | Mixer/output failures now flow into audio health; `/health` still omits speech and audio |
| **4. Real-time & Performance** | Performance & Latency | 3.4 / 5 | +0.2 | MEDIUM | Lock-free mixer callback and Rio batching materially improved the hottest audio path; VR render is still untimed |
| | Real-time Budget Compliance | 3.0 / 5 | — | MEDIUM | Speech finalization budget enforced; 4 of 5 paths still uninstrumented |
| **5. Security** | Security | 3.9 / 5 | — | HIGH | IPC auth/CORS/CSP posture remains strong; recent token-handling fixes were defense-in-depth |
| **6. Domain & Safety** | Voice Accuracy & Safety | 3.0 / 5 | — | MEDIUM | 205-intent grammar fully reachable; confidence score is still captured but never gated |
| **7. Governance** | Traceability | 4.6 / 5 | — | HIGH | ADR, debt, and roadmap indices remain aligned after the Rio/audio updates |
| | Roles & Responsibilities | 4.2 / 5 | +0.1 | HIGH | Process guidance remains strong; crate entry docs now cover 9 of 11 crates |
| **8. Experience** | Usability | 4.1 / 5 | +0.1 | HIGH | TX4/Rio voice-path failures were fixed; onboarding and operator-notification gaps remain |

**Composite: 3.7 / 5** (unweighted average of 13 perspectives; was 3.6)
- Median: 3.9 | Floor: 2.8 (CI/CD & Release)
- Score distribution: 12 of 13 perspectives >= 3.0; 1 perspective below 3.0 (CI/CD)
- Critical-risk perspectives: CI/CD (2.8 — zero release automation), Voice Safety (3.0 — confidence score not gated)
- Largest single movement: Resilience +0.3 (audio callback panic/error handling is no longer silent); second-largest: Observability +0.2 and Performance +0.2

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
- **API-WorldModel coupling** (highest-risk tech debt): `kiki-api` imports `kiki-dcs` internals (`F14Telemetry`, `VaicomState`, `Recipient` — 85 references across 8 files), blocking clean multi-aircraft support and independent API testing.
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

### Testability (4.2 / 5)

**Coverage:**
- ~1,707 Rust `#[test]` / `#[tokio::test]` functions across workspace crates and test modules
- ~1,377 TypeScript test assertions (`expect()` calls) across unit and e2e layers in `rio/` and `desktop/`
- 9 desktop Playwright specs now exercise navigation, services, state viewer, settings, VR overlay, audio/PTT, and CSP smoke on a Windows self-hosted runner
- Binary wire contract fixtures consumed by both Rust and TypeScript — exemplary cross-language pattern
- Cross-language unified-state fixture test validates Rust → HTTP → TS serialization path
- Contract codegen drift checks now cover `desktop/src/contracts/generated-types.ts` alongside the existing Rust and rio outputs
- Recent commits added substantial coverage around the Rio/audio pipeline: lock-free mixer behavior, callback panic/error handling, WS tokenized reconnects, and Rio state transitions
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

### Resilience (3.7 / 5)

**Failure Mode Summary:**

| Source | Failure Behavior | Recovery | Rating |
|--------|-----------------|----------|--------|
| DCS-BIOS UDP | Loops on error, 2s staleness detection | Automatic (UDP connectionless) | 4/5 |
| VAICOM UDP | **Listener dies permanently on socket error** | None — session-permanent loss | 3/5 |
| DCS Lua TCP | Reconnect loop with 2s retry | Automatic | 4/5 |
| Rio (rio) | Local Lane continues independently | Manual restart only, no crash detection | 3.5/5 |
| Desktop UI render | Root + per-view error boundaries contain render failures | Retry for view crashes, Reload for root crash | 4/5 |
| Audio device | Capture and mixer callbacks now record panic/CPAL errors; mixer panic degrades to silence | No hot-unplug recovery, no callback restart/supervisor | 3/5 |
| VR headset | Bridge=None graceful degradation | Consumer disappearance detected but informational only | 4/5 |

**Supervision model is flat**: Fire-and-forget `tokio::spawn` with no restart. Proper `Drop` cleanup and orphan prevention (Job Objects/process groups), but no health polling or auto-restart for any component.

**Backpressure is consistently non-blocking**: All channels use `try_send` with drop policies. Audio drop counters are surfaced in `AudioHealthSnapshot` and `SessionMetrics`. Non-audio drop metrics are logged only, not machine-queryable.

Desktop-side failure containment still includes a root `<ErrorBoundary>`, 12 per-view boundaries, typed `CommandError` normalization on the frontend, and rio error-preserving logging. The material change this round is that CPAL capture/output callback failures are no longer silent: both sides now set observable health flags, and the mixer fills silence on panic rather than leaving undefined output. Core runtime recovery gaps remain: VAICOM listeners still have no restart path, audio device hot-unplug still lacks recovery, and `/health` still returns HTTP 200 even when `ready: false`.

### Observability (4.0 / 5)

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
    "rio":          { "connected": true,  "stale": false, "epoch": 0 }
  }
}
```

- **Readiness:** `ready = rio_connected && (dcsBios || dcsLua || vaicomState || vaicomEvents)` (`server.rs:217–221`)
- **Staleness:** Computed per-request via `Instant::elapsed() > 2s` (`world_model_types.rs:40–44`) — not cached, not stale itself
- **HTTP status:** Always 200, even when `ready: false` — cannot drive status-code-based health probes
- **Auth:** `/health` is exempt from Bearer auth (public route, `server.rs:168`)
- **CORS:** deny-all `CorsLayer::new()` wraps the router outermost, blocking browser cross-origin access to `/v1/*` while leaving non-browser callers unaffected
- **Not covered:** Speech engine and audio subsystem health are not exposed in `/health` (available only through desktop Tauri events)
- **Tests:** Dedicated server tests cover subsystem field presence, ready=true, ready=false (rio off), ready=false (no sources), stale detection, and auth bypass

**What does work well:**
- SSE streaming infrastructure (`/v1/stream`) with multi-lane, versioned frames, ring buffer replay, and `Last-Event-ID` resume — strongest observability surface
- `SessionMetrics` captures per-session duration, outcome, drop counters, latency, grammar swap success
- `AudioHealthSnapshot` now carries capture state, RMS, drop counters, and mixer failure fields (`mixer_error_flag`, `mixer_last_error`) through unified state / desktop status transport
- Frontend crash logging now reaches the Rust log stream instead of stopping at the browser console
- CLI diagnostic tooling (`kiki-cli doctor/trace/replay/monitor/status`) is feature-rich

**What's missing:** No aggregate metrics, no metric export (Prometheus/OTel), no span-based tracing, no cross-process correlation, no error aggregation, no session log retention policy. Speech and audio are still absent from `/health`, and the new mixer-error fields are transported but not yet rendered prominently in production desktop views.

---

## Tier 4: Real-time & Performance

### Performance & Latency (3.4 / 5)

**Well-designed:**
- Audio capture pipeline: lock-free SPSC ring, allocation-free CPAL callback, atomic RMS
- Audio output pipeline: lock-free per-lane SPSC ring buffers plus a dedicated `rio-audio-drain` thread; zero mutex acquisitions on the CPAL mixer callback hot path
- Speech session metrics with `LATENCY_BUDGET_MS=200` and `LATENCY_CRITICAL_MS=500` thresholds
- Backpressure: consistent `try_send` + drop counters across all channels
- Dual resampling (48kHz -> 24kHz for Vosk, 48kHz -> 16kHz for WS) with pre-allocated rubato buffers
- Rio now batches PCM output frames before forwarding them to Core, reducing WS frame overhead and aligning better with resampler chunk boundaries

**Critical concerns:**

| Issue | Constraint | Status |
|-------|-----------|--------|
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

**Mixer output callback:** The hot path is now lock-free, which removes the prior mutex-contention glitch risk. The remaining gap is instrumentation: the callback is still not timed, so there is no proof yet that it consistently stays inside the <5 ms budget under load.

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

**Status since prior baseline:** No tier movement. The auth/CORS/CSP posture that closed the prior HIGH findings remains intact.

*IPC token handling cleanup (PR #45):* Token query construction and URL redaction are now centralized in `kiki_core::ipc_token`, reducing the risk of missing-token regressions and credential leakage in reconnect / audio-WS paths.

*Restrictive CSP + deny-all CORS:* The desktop Tauri app still ships a real CSP, and the HTTP API is still wrapped with outermost deny-all CORS. Those protections remain the decisive controls on the local IPC surface.

Together, these measures still close the last HIGH findings from the earlier assessments; the remaining items are now low/medium-severity hardening work.

**Auth coverage:**

| Endpoint | Protocol | Auth Mechanism |
|----------|----------|----------------|
| `/health` | HTTP | Exempt (readiness probe) |
| `/v1/*` (state, stream, command, etc.) | HTTP | `Authorization: Bearer <token>` (`server.rs:238–268`) |
| Core WS (Rio) | WS | `auth_token` in handshake envelope (`ws_inbound.rs:125`) |
| rio WS | WS | `auth_token` in handshake (`ws.ts:113–139`) |
| Audio WS | WS | `?token=<value>` query param (`audio-ws.ts:120–143`) |

**Remaining open issues:** The intentional no-token dev path, the token file permissions race, and missing WS handshake role validation are now the main residual items. There are no remaining HIGH findings on the current local IPC surface.

**Positive patterns (still in place):** Schema validation at API boundary, version handshake on WebSocket, secret masking in UI, no shell injection (Command::new with explicit args), .gitignore excludes .env files, API keys loaded from environment (not hardcoded).

---

## Tier 6: Domain & Safety

### Voice Accuracy & Safety (3.0 / 5)

**CRITICAL finding:** Vosk confidence score is captured in `RecognitionOutcome::Intent.confidence` but **NEVER used for dispatch gating** — `dispatch_tool_request` at `dispatch.rs:40–64` accepts no confidence parameter. Any recognized word, regardless of confidence, proceeds to dispatch.

**Grammar coverage:** 205 unique intents, all reachable via Fast Lane Vosk grammar. Vocab validation is automated through the contract pipeline.

**Misrecognition risk:** ~30 single-word brevity phrases (`ball`, `clara`, `chaff`, `ecm`, etc.) can trigger from a single recognized word with no extra confirmation step. Combined with the absent confidence gating, ambient cockpit noise matching a brevity word could trigger an unintended command.

**No undo/cancel mechanism** exists for dispatched Jester or DCS commands. Once a voice-triggered command is accepted, there is no confirmation or cancellation path before execution.

**Strong positives:**
- Ambiguous recipient detection is well-implemented
- Radio gating via ADR-007 prevents cross-frequency dispatch
- Channel assignment per ADR-006 ensures correct routing
- GroundCrew requires explicit addressing prefix, reducing false positives

**Gaps:**
- Radio realism modes are specified in documentation but have zero implementation
- No safety classification on intent definitions (info vs action vs destructive)
- No cooldown or cancellation feature exists for Jester or DCS command dispatch; the current hardcoded cooldown map only covers two `SYS.*` actions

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

### Roles & Responsibilities (4.2 / 5)

- **Documentation governance is exceptional**: AFDS v2 standard (683 lines), 4 templates, PR triggers, review gates
- **PR guideline remains a strong contributor asset:** `pr-guideline.md` is a 348-line document covering title format, description rules, template sections, writing guidance with good/bad examples, and a pre-merge checklist
- **Boundary documentation is strong**: Core-Runtime invariant in 3 places, Rio has 4 strict rules with verification commands
- **9/11 crates now have a crate-level entry doc** (`README.md`, `src/README.md`, and/or `architecture.md`). Remaining gaps are `kiki-dcs` and `kiki-elevated-helper`
- **No `contracts/README.md`** defining schema naming, versioning, or addition process
- **No port allocation table** for active ports

---

## Tier 8: Experience

### Usability (4.1 / 5)

**Strengths:**
- VR overlay: 3x3 zone grid, DND flight-phase gating, 3 themes, 4 profiles, accessibility options, desktop zone visualizer
- Fast Lane / Smart Lane interaction model is well-designed for in-cockpit VR use
- `LaunchReadinessView` is a comprehensive pre-flight checklist with clickable navigation
- Toast notification system with severity-appropriate durations and ARIA roles
- CLI tools have exemplary documentation with safety mechanisms
- A root crash page plus 12 view-scoped error boundaries mean a render failure no longer white-screens the entire desktop app
- Structured desktop command errors are normalized in `desktop/src/core/invoke.ts`, making frontend error handling consistent and testable
- Recent runtime/Rio fixes restored the broken TX4/PTT voice path and made audio callback failures observable instead of silently muting output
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

  curve current["Current"]{4.0, 3.0, 4.2, 2.8, 3.7, 4.0, 3.4, 3.0, 3.9, 3.0, 4.6, 4.2, 4.1}

  min 0
  max 5
  graticule polygon
  ticks 5
```

**Governance** remains the strongest zone, with Traceability at 4.6 and Roles & Responsibilities at 4.2. **CI/CD (2.8)** remains the sole perspective below 3.0 because release automation is still absent, while Security, Testability, Observability, and Usability form the next-strongest cluster.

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
2. **Add Dependabot / Renovate** — completes supply-chain security picture alongside cargo/npm audit
3. **Add safety classification to intent definitions** — tag intents with `safety_level` (info/action/destructive) to enable tiered confirmation
4. **Decide whether high-consequence Jester/DCS actions need confirmation or cooldowns** — today those command paths have neither, while `SYS.*` cooldowns remain intentionally minimal
5. **Extract `kiki-world-model` from `kiki-api`** — unblocks multi-aircraft support and cleaner API testing
6. **Generalize telemetry pipeline** — `AircraftTelemetry` trait replacing `F14Telemetry`
7. **Create unified dev startup script** — reduce three-terminal friction
8. **Create provider interface for AI voice** — reduce xAI vendor lock-in
9. **Add Rio process crash detection + auto-restart**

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
| Testability | 4.1 | 4.2 | +0.1 | Runtime/Rio audio work added regression coverage; raw test counts also increased |
| Resilience | 3.4 | 3.7 | +0.3 | Capture/output callback failures are now contained and observable instead of silent |
| Observability | 3.8 | 4.0 | +0.2 | Mixer failure state now flows into audio health / desktop status transport |
| Performance & Latency | 3.2* | 3.4 | +0.2 | Lock-free mixer callback and Rio batching improved the audio hot path materially |
| Roles & Responsibilities | 4.1 | 4.2 | +0.1 | Crate entry-doc coverage improved to 9/11 crates |
| Usability | 4.0 | 4.1 | +0.1 | TX4/PTT voice-path failures were fixed, improving the main interaction loop |

### Stable Ratings Since Prior Baseline

- Architecture: 4.0 / 5
- Expandability: 3.0 / 5
- CI/CD & Release: 2.8 / 5
- Real-time Budget Compliance: 3.0 / 5
- Security: 3.9 / 5
- Voice Accuracy & Safety: 3.0 / 5
- Traceability: 4.6 / 5

\* The prior profile was internally inconsistent on Performance & Latency: the executive summary used `3.2`, while the section header and radar still showed `3.0`. This refresh normalizes the score to `3.4` based on current code evidence.

### Commits Since Baseline

4 commits from `57b2c8d` to `d928a0a`:

| Commit | Summary | Tiers Affected |
|--------|---------|----------------|
| `d928a0a` | fix(runtime): resolve audio callback panic safety tech debt (#47) | 3, 4, 8 |
| `2a724a8` | feat(runtime,rio): lock-free audio pipeline with drain thread (#46) | 2, 3, 4 |
| `93a9fa1` | fix(runtime,rio): resolve PTT audio pipeline failures (#45) | 3, 5, 8 |
| `71934fb` | refactor!: consolidate "Agent Service" terminology to "Rio" (#44) | 1, 3, 7, 8 |

### Delivered Changes Since Prior Baseline

- ~~**Consolidate “Agent Service” terminology to “Rio”**~~ — Done (PR #44; docs, wire terms, settings keys, status fields, and UI labels are now aligned on Rio)
- ~~**Fix the broken TX4/PTT Rio audio path**~~ — Done (PR #45; tokenized audio-WS connect URLs, shared token helpers, xAI URL fix)
- ~~**Eliminate mutexes from the CPAL mixer hot path**~~ — Done (PR #46; lock-free per-lane SPSC mixer plus dedicated `rio-audio-drain` thread)
- ~~**Make audio callback failure observable**~~ — Done (PR #47; capture/mixer callback panic containment and mixer error fields added to audio health transport)
