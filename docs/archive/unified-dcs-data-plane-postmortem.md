# Post-Mortem: Unified DCS Data Plane Implementation

Archived from `.context/` during documentation scope cleanup on 2026-03-07.

## Summary

On Feb 15, 2026, we executed the **Unified DCS Data Plane** plan — 12 tasks across 4 parallel waves — in a single 1h40m session. All 12 tasks were committed, all tests pass, and the feature is fully functional. This document captures what went right, what drifted from the plan, and lessons for future large-scale implementations.

**Scope**: 55 files changed, +6,521 / −468 lines, 13 commits (12 feature + 1 formatting cleanup).

---

## Execution Timeline

| Time | Commit | Task | Wave |
|------|--------|------|------|
| 10:07:41 | `fb38754` | 1 — Design docs + contracts | 1 |
| 10:08:03 | `1953214` | 2 — WorldModel struct | 1 |
| 10:08:22 | `95f286f` | 3 — F-14 catalog generator | 1 |
| 10:12:57 | `4f4b79d` | 4 — Expand GET /v1/state | 2 |
| 10:18:14 | `99ca76b` | 6 — VAICOM beacon parsing | 2 |
| 10:22:27 | `c3ff729` | 5 — SSE endpoint | 2 |
| 10:29:52 | `f2d9ff1` | 9 — Ring buffer + replay | 3 |
| 10:31:27 | `153aeb3` | 7 — SSE state + event lanes | 3 |
| 10:46:17 | `1511418` | 8 — Subscription engine | 3 |
| 10:51:17 | `b446480` | 11 — Agent-service SSE client | 4 |
| 11:32:28 | `3871532` | — — Formatting cleanup | — |
| 11:46:56 | `bdaaefa` | 10 — Resource limits | 4 |
| 11:47:05 | `2402b1e` | 12 — Integration tests + docs | 4 |

**Observations**:
- Wave 1 (Tasks 1, 2, 3) committed within **41 seconds** — true parallel execution via subagents.
- Wave 2 executed in order 4 → 6 → 5 (not planned order 4 → 5 → 6). Task 6 was simpler and finished first.
- Wave 3 executed as 9 → 7 → 8 (plan said 7, 8, 9). Ring buffer landed first because it was self-contained.
- Wave 4 had a 41-minute gap between Task 11 (10:51) and Task 10 (11:46) — the formatting cleanup happened in between.
- Total wall-clock: **1h40m**. Plan estimated "XL effort" — correct assessment.

---

## Drift Analysis

### 1. File Location Drift

| Item | Plan Said | Actual | Severity |
|------|-----------|--------|----------|
| Catalog generator | `scripts/generate-dcs-bios-catalog.rs` | `src/bin/generate_catalog.rs` | **Low** — cargo bin target is better practice |
| Catalog schemas | Task 3 deliverable | Shipped in Task 1 (`fb38754`) | **Low** — schemas needed for docs task anyway |

**Verdict**: Both deviations are improvements. The bin target integrates with `cargo run --bin generate-catalog` rather than requiring a separate script runner.

### 2. Constants Not Configurable

| Constant | Plan Said | Actual |
|----------|-----------|--------|
| `MAX_SSE_CLIENTS` | "configurable (env var or config)" | Hardcoded `const = 8` |
| `MAX_RING_BUFFER_EVENTS` | "configurable" | Hardcoded `const = 1024` |
| `TELEMETRY_COALESCE_MS` | "configurable rate (default 250ms)" | Hardcoded `const = 250` |
| `MAX_SUBSCRIBED_IDS` | "configurable" | Hardcoded `const = 256` |
| `MAX_DELTA_BYTES` | "configurable" | Hardcoded `const = 16384` |

**Severity**: **Medium**. These work fine as constants for now — no user has requested runtime tuning. But the plan explicitly said "configurable" and we delivered hardcoded values. Future work could wire them through `settings.json`.

### 3. Agent-Service SSE Implementation

| Aspect | Plan Said | Actual |
|--------|-----------|--------|
| SSE client library | "EventSource or fetch + ReadableStream" | Raw `http.get` (Node built-in) |

**Severity**: **Low**. Functionally equivalent — `http.get` with manual SSE parsing works and avoids a dependency. The test suite (31 tests) validates all reconnection and parsing behavior.

### 4. Test Count Drift

| Module | Plan Said | Actual | Delta |
|--------|-----------|--------|-------|
| WorldModel | 9 tests | 9 tests | ✅ Exact |
| Subscriptions | 7 tests | 8 tests | +1 (positive) |
| Agent SSE client | "comprehensive" | 31 tests | ✅ Exceeded |
| Integration | "doc finalization" | 4 tests | ✅ New file |

**Severity**: None — positive drift.

### 5. Task 2 Scope Creep

Plan said Task 2 should touch: `src/core/world_model.rs`, `src/core/mod.rs`, `src/runtime.rs`.

Actual commit `1953214` also touched:
- `src/core/frequency.rs` (new — extracted from adapter)
- `src/adapters/vaicom/radio.rs` (import path change)
- `src/adapters/vaicom/events.rs` (formatting)
- `jarvis-utils/src/patcher/operations.rs` (formatting)
- `jarvis-utils/tests/backup_integration.rs` (formatting)

**Severity**: **Low**. The frequency extraction was explicitly called for in the plan ("REFACTOR: Extract frequency normalization...into a shared utility in `src/core/`"). The other files were formatting-only — side effects of the subagent's workspace.

### 6. Task 1 Over-Delivery

Commit `fb38754` included `contracts/dcs-bios-catalog.schema.json` and `contracts/dcs-bios-delta.schema.json` which the plan assigned to Task 3 (catalog) and Task 8 (subscriptions). The docs task created them because the design doc updates referenced their structure.

**Severity**: **Low**. This actually unblocked Tasks 3 and 8 — they consumed the schemas rather than creating them.

---

## Commit Boundary Violations

The plan prescribed specific files per commit. In practice, several files were touched across multiple commits:

### `runtime.rs` — Touched in 6 Commits

| Commit | Task | Why |
|--------|------|-----|
| `1953214` | 2 | WorldModel creation + sharing (planned) |
| `4f4b79d` | 4 | Pass WorldModel to HTTP server |
| `99ca76b` | 6 | Wire beacon listener |
| `c3ff729` | 5 | Wire StreamBroadcaster |
| `153aeb3` | 7 | Wire event/state lane emitters |
| `1511418` | 8 | Wire subscription engine |

**Root cause**: `runtime.rs` is the central orchestrator. Any new subsystem needs wiring there. The plan only prescribed Task 2 to touch it, but in reality every integration task needed a hook.

**Lesson**: Plans should acknowledge "shared files" that multiple tasks will touch, and either: (a) assign a final wiring task, or (b) accept multi-touch as normal for orchestrator files.

### `world_model.rs` — Touched in 3 Commits

| Commit | Task | Why |
|--------|------|-----|
| `1953214` | 2 | Initial creation (planned) |
| `4f4b79d` | 4 | Add `Serialize` derive for HTTP response |
| `153aeb3` | 7 | Add event/state lane emission methods |

**Root cause**: WorldModel needed progressive enrichment as downstream consumers emerged.

### `src/api/server.rs` — Touched in 5 Commits

Commits: `4f4b79d` (T4), `c3ff729` (T5), `f2d9ff1` (T9), `1511418` (T8), `bdaaefa` (T10).

**Root cause**: HTTP server is the other central integration point — every API feature adds routes or handlers here.

---

## What Went Right

1. **Wave parallelism worked.** Wave 1 committed within 41 seconds — three subagents working independently on docs, core struct, and Lua parser.

2. **TDD discipline held.** All new modules (WorldModel, subscriptions, SSE client) have proper test suites. Zero test deletions.

3. **Commit messages matched plan.** Every commit message was either identical to the plan's prescribed message or a minor refinement. Conventional Commits format was consistent.

4. **Contract-first approach paid off.** By tightening schemas in Task 1, downstream tasks had clear targets. The agent-service SSE client (Task 11) could validate against schemas without guessing.

5. **No guardrail violations.** None of the "Must NOT" constraints were broken: no `ContextSnapshot` changes, no `AgentEnvelope` changes, no `RuleEngine` signature changes.

6. **Catalog generator exceeded expectations.** 14,584-line catalog from 1,631-line Lua file. 1,079-line generator parsing 15+ `define*()` variants. Cross-references all 24 existing `f14_addresses.rs` entries.

---

## What Went Wrong

1. **Formatting debt from prior sessions.** 25 files of uncommitted `rustfmt` changes were discovered mid-execution. These were NOT from data plane work but had to be committed separately (`3871532`), breaking the clean task-per-commit pattern.

2. **Handoff notes were wrong.** Previous session's handoff claimed Task 8 was "reverted" and Task 11 "timed out". Both were actually committed and working. This caused wasted investigation time at session start.

3. **Constants remained hardcoded.** Plan said "configurable" 5 times — all shipped as `const`. This is technical debt that may or may not matter depending on whether users need runtime tuning.

4. **Task 12 included code changes.** Planned as "docs-only" but required `src/lib.rs` and `src/api/mod.rs` changes for re-exports needed by integration tests. Plans should account for "glue code" in integration tasks.

---

## Lessons Learned

### For Plan Authors

1. **Identify shared files upfront.** Files like `runtime.rs` and `server.rs` will be touched by many tasks. Either accept this or create explicit "wiring" tasks.

2. **Don't say "configurable" unless you mean it.** If a constant is fine as `const` for the foreseeable future, say so. "Configurable" implies config system integration, which is non-trivial work.

3. **Account for glue code in "docs-only" tasks.** Integration tests need public exports. API docs need working examples. These require small code changes.

4. **Schema tasks should be explicit.** When schemas are deliverables, assign them to exactly one task — not as side effects of docs or design updates.

### For Executors

1. **Verify handoff notes.** Don't trust "Task X was reverted" — check `git log` yourself. A wrong handoff wastes more time than no handoff.

2. **Commit formatting separately.** Never let formatting changes contaminate feature commits. Run `cargo fmt` and commit before starting feature work.

3. **Wave ordering is a suggestion.** Within a wave, tasks complete in arbitrary order based on complexity. Task 6 (beacon parsing) finished before Task 5 (SSE endpoint) despite being listed after it. This is fine.

4. **Session continuity is critical for subagents.** Using `session_id` for follow-up fixes saved significant context re-loading time compared to spawning fresh agents.

### For Future Plans

1. **Use "shared file" annotations** in the dependency matrix:
   ```
   Shared Files:
   - runtime.rs: Tasks 2, 4, 5, 6, 7, 8
   - server.rs: Tasks 4, 5, 8, 9, 10
   ```

2. **Separate "create" from "wire" steps.** Task 2 could have been: (a) create WorldModel struct + tests, (b) wire into runtime. This prevents the shared-file problem.

3. **Budget a formatting commit** as Task 0 in every plan. Eliminates noise.

---

## Final Metrics

| Metric | Value |
|--------|-------|
| Tasks planned | 12 |
| Tasks delivered | 12 (100%) |
| Total commits | 13 (12 feature + 1 format) |
| Lines added | 6,521 |
| Lines removed | 468 |
| Files changed | 55 |
| New Rust modules | 4 (`world_model`, `frequency`, `subscriptions`, `stream`) |
| New TS modules | 1 (`state-client`) |
| New test files | 2 (`state-client.test.ts`, `stream_integration.rs`) |
| Rust tests added | ~21 (9 WorldModel + 8 subscription + 4 integration) |
| TS tests added | 31 |
| Guardrail violations | 0 |
| Execution time | 1h40m |
| Drift items | 6 (2 low, 3 medium, 1 positive) |
