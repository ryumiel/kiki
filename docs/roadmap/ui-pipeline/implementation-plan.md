# UI Pipeline Implementation Plan

> **Created:** 2026-02-28
> **Last reviewed:** 2026-02-28 (architect + critic)
> **Scope:** UI observability signals, architecture hardening, frontend Views A–D

This plan synthesizes two reference documents into a phased execution roadmap
for the UI/VR pipeline:

- [arch-review.md](arch-review.md) — UI layer architecture assessment, concerns, and recommendations
- [signal-catalog.md](signal-catalog.md) — observability signal inventory, UX Views, and transport rules

---

## Goals

1. **End-to-end session tracing** — a single PTT press produces a correlated
   trace from speech recognition through dispatch to overlay feedback.
2. **Pilot-facing UX Views** — four cockpit dashboards (Voice HUD, Radio Panel,
   Action Feedback, System Health) backed by real signals on Tauri IPC.
3. **Architecture hardening** — reduce `main.rs` to a thin bridge, eliminate
   dead overlay code, make VR tests cross-platform, and type the frontend API.

---

## Phase 1 — Foundations

*Unblock all downstream work by fixing structural issues and establishing
session correlation.*

| # | Task | Source | Effort | Description |
|---|------|--------|--------|-------------|
| 1.1 | Extract `RuntimeWiring` from `main.rs` | [Arch #1](arch-review.md#1-mainrs-is-a-large-composition-root) | ~3–4 days | Move the ~360-line setup closure (in a 700-line file) into a `RuntimeWiring` struct that takes `CoreRuntime + config` and produces all `Arc`'d handles without Tauri. Requires decoupling `AppHandle` references, handling `block_on`/`spawn` sequencing, and defining init/shutdown lifecycle independent of Tauri window events. `main.rs` becomes ~50 lines of Tauri glue. |
| 1.2 | Remove dead `overlay/events.rs` | [Arch #2](arch-review.md#2-dual-overlay-event-systems) | ~1 hour | The global `OnceLock<mpsc::Sender<OverlayEvent>>` has no subscribers. Remove it to eliminate confusion before adding new overlay signals. |
| 1.3 | P0: Session correlation | [Signal P0](signal-catalog.md#session-correlation-model) | ~1 day | Thread Vosk `session_id` through `RecognitionResult` → `dispatch_tool_request()` → `ToolRequest.traceId` → `ToolResponse.traceId` → `OverlayPayload.traceId`. No schema changes needed. Validated call chain touches 6+ production files (`speech/actor.rs`, `speech/ptt_dispatcher.rs`, `speech/dispatch.rs`, `runtime/mod.rs`, `core/overlay.rs`, `core/tool_bridge.rs`) plus their tests. |

**Recommended sequencing (risk cut):**
- Do **1.2** first (small cleanup; reduces confusion around overlays).
- Do **1.3** before **1.1** (session correlation is easier before refactoring the composition root — threading `session_id` through existing call sites is safer before those call sites move).

**Rollback strategy for 1.1 (highest-risk refactor):**
- Write smoke tests against the *existing* monolithic `main.rs` before extraction begins, so there is a regression baseline.
- Keep the extraction behind a feature gate or in a long-lived branch until smoke tests pass equivalently on the extracted `RuntimeWiring` path.
- Define a minimum smoke-test set: CoreRuntime init, SpeechHandle construction, PttEventLoop spawn, VR handle creation (Windows), BridgeClient observer setup.

**Exit criteria:**
- `main.rs` is primarily Tauri glue (setup + command registration + window/tray wiring)
- `RuntimeWiring` can be constructed in a unit test without starting Tauri
- Smoke tests (≥5 subsystem init validations) pass without panicking
- `traceId` populated end-to-end on local dispatch path
- Dead overlay channel removed

---

## Phase 2 — UX-Facing Signals

*Deliver View A ("Am I Understood?") and View C ("Did It Work?") signals.*

| # | Task | Source | Effort | Description |
|---|------|--------|--------|-------------|
| 2.1 | P1: Event `kind` discriminator | [Signal P1](signal-catalog.md#event-payload-typing) | ~0.5 day | Add `kind` field to `eventFrame.payload` in `stream-frame.schema.json`; update `emit_event()` in `stream.rs`. Zero SSE consumers = zero breakage. |
| 2.1b | P1: PTT start contract reconciliation | [Signal P1](signal-catalog.md#roadmap) | ~0.5 day | Reconcile `contracts/ptt-start.schema.json` with runtime `ptt_start` payload shape (`session_id`, `ptt_start_ms`, nullable `ptt_channel` on some paths). Align producer + validation semantics before shipping new PTT lifecycle/UI events. |
| 2.2 | P2: Partials wiring | [Signal P2](signal-catalog.md#speech-recognition-local-vosk--agent) | ~0.5 day | Bridge `SpeechHandle::subscribe_partials()` → Tauri Event `recognition-partial` in PTT event loop (generalize from `test_recognition` command). |
| 2.3 | P2: UX event contracts (schema + TS types) | (Plan decision) | ~1 day | Plan-added hardening task: treat UX-facing Tauri Events as **contracts** by adding JSON schemas under `contracts/` and generating/hand-authoring TypeScript types so frontend/backend share stable payload shapes. Lock down event names + required fields before emitting new event kinds. Budget includes schema iteration and review. |
| 2.4 | P2: Per-action UX events | [Signal P2](signal-catalog.md#catalog) | ~1.5 days | Emit per-action events via Tauri IPC using the contract-backed payloads: `recognition_final`, `fallback_engaged`, `tool_dispatched`, `tool_blocked`, `tool_completed`. Backs View A confidence + View C confirmations. |
| 2.5 | P2: PTT lifecycle emits | [Signal P2](signal-catalog.md#ptt--who-are-we-listening-to) | ~1 day | Emit begin/end PTT session events (with Vosk `session_id`, channel, timestamps) via Tauri Event. Backs View A "recording" indicators. |
| 2.6 | P2: Transcript extensibility | [Signal P2](signal-catalog.md#transcript-extensibility) | ~1 day | Add `local_recognition` category + optional `confidence`/`recipient_class`/`session_id`/`intent_id` fields to `TranscriptEntry` and schema. Backs View B unified log. |

### Event Semantics (Contract Notes)

To avoid ambiguity between *"dispatched"*, *"executed"*, and *"responded"*, define these semantics and keep them stable:

- `tool_dispatched`: emitted when a ToolRequest is constructed and handed to the executor/bridge (includes `traceId`, `intent_id`, and any recipient/radio context).
- `tool_completed`: emitted only when the tool was **executed locally** (`ToolResponse.executed == true`).
- `tool_blocked`: emitted when the tool was **not executed** due to a gating/validation reason (`ToolResponse.executed == false` with `blockedReason`).
- ~~`tool_failed`~~: **Deferred.** Originally proposed for unexpected internal errors where no structured `blockedReason` exists. Removed from the initial schema to reduce commitment surface. If a real use case emerges post-Phase 2, add it in a future phase with concrete consumer requirements.
- Remote execution clarification: if execution is delegated/non-local, emit a distinct terminal event (or include an explicit `source`) so users do not interpret `tool_dispatched` as completion.

### Mini-ADR: UX Event Contracts (Tauri IPC)

**Status:** Proposed (locks naming + required fields for Phase 2.3)

**Decision:** Treat UX-facing Tauri events as contract-backed payloads with a stable `kind` discriminator and required fields.

**Vocabulary alignment:** The `kind` values defined here MUST be reused verbatim for SSE `eventFrame.payload.kind` (Phase 2.1) so we maintain a single canonical event taxonomy across transports. During transition, the SSE server may continue to emit legacy `eventType` for backwards compatibility, but new consumers SHOULD rely on `kind` only.

**Event envelope (recommended):** Every UX event payload MUST include:

- `kind: string` — discriminator (single source of truth; do not use multiple discriminator keys)
- `observedAt: string` — RFC3339 timestamp (UTC)

**Correlation fields:**

- For all events in a PTT recognition session, include `sessionId: string` (Vosk UUID).
- For tool outcome events, include `traceId: string` and set it equal to `sessionId` for PTT-driven actions (Phase 1.3).

**Contract scope:** These are the MVP event kinds required for Views A–C. Suggested schema file naming is included to keep artifacts discoverable.

| Tauri Event Name | `kind` | Required fields (in addition to envelope) | Notes | Suggested schema |
|---|---|---|---|---|
| `recognition-partial` | `recognition_partial` | `sessionId`, `text` | High-frequency; do not send to SSE. | `contracts/ui-event-recognition-partial.schema.json` |
| `ptt-session` | `ptt_session_begin` | `sessionId`, `channel`, `pttStartMs` | Begin event for View A recording indicators/timers. | `contracts/ui-event-ptt-session.schema.json` |
| `ptt-session` | `ptt_session_end` | `sessionId`, `channel`, `pttEndMs`, `timedOut` | End event; `timedOut` indicates forced release path. | `contracts/ui-event-ptt-session.schema.json` |
| `ux-event` | `recognition_final` | `sessionId`, `rawTranscript`, `recipientClass`, `intentId` | Persist separately via transcript extensibility (2.6). | `contracts/ui-event-ux.schema.json` |
| `ux-event` | `fallback_engaged` | `sessionId`, `recipientClass`, `reason` | Reason is human-readable (or a stable enum if one exists). | `contracts/ui-event-ux.schema.json` |
| `ux-event` | `ambiguous_recipient` | `sessionId`, `recipientClass`, `candidates` | Recipient stem matched multiple callsigns on frequency. `candidates` is `string[]` (minItems: 2). | `contracts/ui-event-ux.schema.json` |
| `ux-event` | `tool_dispatched` | `traceId`, `intentId` | Emitted when ToolRequest is handed to executor/bridge. | `contracts/ui-event-ux.schema.json` |
| `ux-event` | `tool_blocked` | `traceId`, `intentId`, `blockedReason` | Emitted when `ToolResponse.executed == false`. | `contracts/ui-event-ux.schema.json` |
| `ux-event` | `tool_completed` | `traceId`, `intentId` | Emitted when `ToolResponse.executed == true` (executed locally). | `contracts/ui-event-ux.schema.json` |

**Implementation guidance:**

- Prefer a single Tauri channel (`ux-event`) for low-frequency per-action events and distinguish via `kind`.
- Keep `recognition-partial` separate to protect consumers from high-frequency traffic.
- If a payload field is not yet available at a producer boundary, either (a) extend the producer to supply it, or (b) do not emit that kind until the field is available. Avoid "nullable required" correlation fields.
- UX events are **fire-and-forget** (consistent with existing overlay pattern). Tauri's `emit()` silently drops if no frontend window is open (VR-only mode). If a late-connecting frontend needs catch-up, rely on polling `get_core_state` for current state and `/v1/transcripts` for history — do not buffer transient UX events.

### Verification Strategy (Phase 2)

The plan must verify that events are emitted *correctly* and *in the right order*, not just that they compile:

- **Event sequence integration test:** Construct a mock PTT press → inject a Vosk `RecognitionResult` → run through `PttDispatcher::dispatch()` → assert that the emitted UX event sequence matches `[ptt_session_begin, recognition_partial*, recognition_final, tool_dispatched, tool_completed|tool_blocked, ptt_session_end]` with correct `sessionId`/`traceId` correlation.
- **Test harness:** Record emitted Tauri events via a test `AppHandle` mock or channel collector. Assert event ordering, required field presence, and `kind` discriminator values.
- **No-window safety:** Confirm that event emission does not panic or block when no frontend window is attached (VR-only mode).

**Exit criteria:**
- Views **A–C** have their minimum required signals on Tauri IPC
- `recognition-partial` events flow during PTT hold
- Per-action events correlate via `traceId`
- Schema changes are backward-compatible

> Note: View **D** ("Green Light") is primarily delivered by Phase 4 health signals; if you want a Phase 2 MVP for View D, pull `audio_capture_active` + minimal agent freshness into Phase 2 as an explicit task.

**Dependencies:**
- 2.4, 2.5, 2.6 depend on Phase 1.3 (session correlation).
- 2.4 also depends on 2.1 (kind taxonomy locked) and 2.3 (UX event payload contract finalized).
- 2.3 can start earlier (schema/type design), but should include `traceId` in required fields and align with the Phase 1.3 correlation model.
- 2.2 is independent, but partials remain excluded from SSE `event` lane.
- 2.1 and 2.1b are independent and can start in parallel with Phase 1; 2.1b should complete before 2.5.

---

## Phase 3 — Frontend & Testability

*Make the frontend consumable and the VR pipeline testable.*

| # | Task | Source | Effort | Description |
|---|------|--------|--------|-------------|
| 3.1a | `coreApi.ts` migration strategy | (Review addition) | ~0.5 day | Decide: incremental migration (per-component, with lint rule) vs. big-bang. Audit ~53 `invoke()` call sites across 7+ component files and ~15 test files with direct `invoke()` mocks. Determine whether TS types are hand-authored or generated from Rust command signatures (hand-authored = another drift surface; generator = upfront tooling cost). |
| 3.1b | Expand `coreApi.ts` typed SDK | [Arch #6](arch-review.md#6-launcher-frontend-has-thin-api-abstraction) | ~2–3 days | Wrap all Tauri commands into a typed API layer with consistent error handling. Migrate components per the strategy from 3.1a. Update test mocks to use the API layer. |
| 3.2 | Frontend Views A–D | [Signal UX Views](signal-catalog.md#user-facing-ux-views-the-pilots-perspective) | ~3–4 days | Build the four pilot-facing views consuming Phase 2 signals: Voice HUD, Radio Panel, Action Feedback, System Health. |
| 3.3 | Trait-gate `Atlas` rendering | [Arch #3–4](arch-review.md#3-kiki-vr-compositor-atlas-depends-on-windows-apis) | ~2 days | Introduce `trait AtlasRenderer` with Direct2D impl + headless stub. Extract `VrBridgeState` from `VrBridge`. Note: 13 of 21 VrBridge tests are *already* cross-platform (zone state, widget conversion, mappings). This unlocks the remaining ~8 bridge-level tests that construct `VrBridge::new()`/`with_settings()` (which require Atlas COM + ShmProducer) for Linux CI. |

**Exit criteria:**
- No `invoke()` calls outside `coreApi.ts` (enforced by lint rule or code review checklist)
- API wrapper returns a consistent result/error shape
- All 21 `VrBridge` tests pass on Linux (13 already passing + 8 unlocked by trait-gate)
- All four Views rendered in launcher UI

---

## Phase 4 — Health & Polish

*Complete the "Green Light" dashboard and debugging surfaces.*

| # | Task | Source | Effort | Description |
|---|------|--------|--------|-------------|
| 4.1 | P3: Audio health signals | [Signal P3](signal-catalog.md#audio-streaming-health) | ~1 day | Add `audio_capture_active` to unified state; add `GET /v1/debug/metrics` endpoint. |
| 4.2 | P3: Normative channel rules (ADR) | [Signal P3](signal-catalog.md#channel-assignment-rules) | ~0.5 day | Promote channel assignment rules to MUST via ADR when first SSE consumer is deployed (depends on 2.1 `kind` standardization). |
| 4.3 | VR recognition/dispatch overlays | [Signal catalog](signal-catalog.md#overlay--vr-presentation) | ~1 day | Reuse existing `subtitle`/`comms_card` widget kinds for recognition state and dispatch status in VR. No new `OverlayPayload` variants. |
| 4.4 | OpenXR layer test extraction | [Arch #5](arch-review.md#5-openxr-layer-has-minimal-automated-testing) | ~1.5 days | Extract `rebuild_quad_layers()` as pure function; add unit tests for dispatch table and quad layer math without D3D11. |
| 4.5 | VR pipeline integration validation | [Arch #7](arch-review.md#7-no-integration-test-for-the-full-vr-pipeline) | ~1–2 days | Add an integration harness/smoke validation proving Core → `kiki-vr` → shmem → OpenXR-facing output path stays coherent for representative overlay payloads. |

**Exit criteria:**
- View D fully functional with audio/agent health indicators
- VR overlays show recognition feedback
- `GET /v1/debug/metrics` available for troubleshooting
- Channel assignment rules documented as ADR
- At least one integration validation covers end-to-end VR overlay path boundaries

---

## Dependency Graph

```
Phase 1 (Foundations) — recommended order: 1.2 → 1.3 → 1.1
  1.2 Remove dead overlay (first)
  1.3 P0 Session correlation ──┬── 1.1 RuntimeWiring (after 1.3)
                               │
Phase 2 (UX Signals)           │
  2.1 Event kind discriminator ── 2.3 UX event contracts
  2.1b PTT start contract ── 2.5 PTT lifecycle (needs 1.3 + 2.1b)
  2.2 Partials wiring (independent)
  2.4 Per-action UX events (needs 1.3 + 2.1 + 2.3)
  2.6 Transcript ext (needs 1.3)
                               │
Phase 3 (Frontend)             ▼
  3.1a coreApi migration strategy
  3.1b coreApi.ts SDK (needs 3.1a) ── 3.2 Frontend Views (needs 2.*)
  3.3 Atlas trait-gate (independent)
                               │
Phase 4 (Health/Polish)        ▼
  4.2 Normative rules (needs 2.1 + first SSE consumer milestone)
  4.1, 4.3, 4.4, 4.5 independent after Phase 2
```

---

## Estimated Timeline

| Phase | Effort (single dev) | Cumulative |
|-------|---------------------|------------|
| Phase 1 — Foundations | ~5–6 days | ~5–6 days |
| Phase 2 — UX Signals | ~7–8 days | ~12–14 days |
| Phase 3 — Frontend & Testability | ~8–9 days | ~20–23 days |
| Phase 4 — Health & Polish | ~5–6 days | ~25–29 days |

**Total: ~25–29 days** (single developer, including review + testing buffer)

**Parallelism opportunity:** With two developers, Phase 1 can split (dev A: 1.3 session correlation, dev B: 1.2 cleanup + smoke tests for 1.1), and Phase 3 can split (dev A: 3.1a/3.1b coreApi, dev B: 3.3 Atlas trait-gate). This brings the timeline closer to **20–22 days**.

---

## Risk Flags

| Risk | Mitigation |
|------|------------|
| **Phase 1.1** (`RuntimeWiring`) touches the Tauri setup boundary — highest-risk refactor | Write smoke tests against existing monolithic `main.rs` first; keep feature gate / branch until parity proven; define minimum 5 subsystem-init smoke tests. See rollback strategy in Phase 1. |
| **Phase 1.1** has deep entanglement: `block_on` sequencing, `AppHandle` refs, platform-conditional VR wiring, shutdown coordination | Partial extraction is acceptable as a fallback scope — extract only non-Tauri-dependent subsystems if full extraction proves too risky in one pass. |
| **Phase 2** effort estimates are tight for contract design + implementation + schema iteration | Buffered from 5–6 to 7–8 days. If 2.3 contract design takes longer than 1 day, defer 2.6 (transcript extensibility) to Phase 3. |
| **Phase 3.1** (`coreApi.ts`) touches 53+ invoke sites + 15 test files | Migration strategy decision (3.1a) must precede implementation; incremental migration with lint rule preferred over big-bang. |
| **Phase 3.3** (Atlas trait-gate) may surface hidden COM dependencies in test fixtures | Budget extra time for Windows CI validation; keep Direct2D path as the default. |
| **Phase 2.3–2.4** (contract + per-action events) has naming/contract decisions | Lock down event names + required payload fields in the mini-ADR before implementation. |

---

## Review Notes

### Architect Review (2026-02-28)

**Validated claims:**
- `main.rs` setup closure is ~362 lines in a 700-line file (plan said "~500 lines" — corrected to ~360)
- `overlay/events.rs` is confirmed dead: `subscribe_to_events()` has zero call sites; 2 emitters in `process.rs` send to a channel nobody reads
- `traceId` is hardcoded `None` on all local dispatch paths (confirmed in `dispatch.rs` L52, `overlay.rs` render methods, test assertions)
- `coreApi.ts` wraps 2 of ~53 `invoke()` call sites (~4% coverage)
- PTT start schema has confirmed contract drift: runtime sends `session_id` + `ptt_start_ms` + nullable `ptt_channel`, schema has `additionalProperties: false` — would fail validation
- Event frame lacks `kind` discriminator (only `statusFrame` has it)

**Corrections applied:**
- Phase 1.1 estimate increased from ~2 to ~3–4 days (entanglement: `block_on` sequencing, `AppHandle` refs, shutdown ordering)
- Phase 1.3 file count corrected from ">5" to "6+ production files" with specific file list
- Phase 3.3 test count corrected: 13 of 21 tests are already cross-platform; trait-gate unlocks ~8, not ~20
- `tool_failed` deferred from initial schema (unclear consumer requirements, premature commitment surface)

**Key architectural endorsements:**
- Recommended sequencing override (1.2 → 1.3 → 1.1) is the correct risk-minimizing order
- Single `ux-event` channel with `kind` routing avoids Tauri event namespace sprawl
- Contract-first approach (2.3) prevents PTT-start-style drift

### Critic Review (2026-02-28)

**Gaps addressed:**
- Added verification strategy for Phase 2 (event sequence integration test + test harness)
- Added rollback strategy for Phase 1.1 (smoke tests first, feature gate, minimum 5 subsystem validations)
- Added `coreApi.ts` migration strategy sub-task (3.1a) before implementation
- Added 2.1b → 2.5 dependency in graph (PTT lifecycle needs reconciled PTT start contract)
- UX event error handling clarified: fire-and-forget, no event buffering, VR-only mode is safe

**Timeline adjustment:**
- Single-developer estimate increased from 20–22 to 25–29 days (+30% buffer)
- Two-developer parallelism opportunity documented to achieve original 20–22 day target
- Phase 2 buffered from 5–6 to 7–8 days (contract design iteration)

**Standing concerns (accepted risks):**
- Hand-authored TS types in `coreApi.ts` create a drift surface (mitigated by 3.1a strategy decision)
- Phase 4 VR pipeline integration test (4.5) has no precedent in the project — effort may exceed 2 days

---

## Progress Log

<!-- Update this section as phases are completed -->

| Date | Phase | Status | Notes |
|------|-------|--------|-------|
| 2026-02-28 | -- | Plan created | Synthesized from arch-review + signal-catalog |
| 2026-02-28 | -- | Plan reviewed | Architect + critic review applied; estimates adjusted, corrections incorporated |
| 2026-02-28 | 1.2 | **Complete** | Dead `overlay/events.rs` removed — deleted overlay/ directory, cleaned 2 `emit_event` calls from `process.rs`, removed `mod overlay` from `main.rs`. Zero references remain. |
| 2026-02-28 | 1.3 | **Complete** | `session_id` threaded as `trace_id` end-to-end: `RecognitionResult` → `dispatch_tool_request()` → `ToolRequest.trace_id` → `ToolResponse.trace_id` → `OverlayCard.trace_id` → `OverlayPayload.trace_id`. 8 files modified, 3 new tests added. All 1,245 workspace tests pass. |
| 2026-02-28 | 1.1 | **Complete** | `RuntimeWiring` extracted to `src/ui-desktop/wiring.rs` (509 lines). `main.rs` reduced from 625→427 lines (setup from ~310→~45 lines). `new(Handle)` is Tauri-independent; `wire_tauri()` handles `AppHandle`-dependent wiring. 9 smoke tests added. 160 launcher tests pass. |
| 2026-02-28 | Phase 1 | **Complete** | All exit criteria met. Commit `dc360be`. Code review: APPROVED with 3 minor issues (see below). |
| 2026-02-28 | 2.0 | **Complete** | `session_id` threaded through `PttPressOutcome::SessionStarted` → PTT event loop. `on_ptt_start_async()` returns `Result<String, String>`. 4 files modified. |
| 2026-02-28 | 2.1+2.1b | **Complete** | Event `kind` discriminator added to `emit_event()` with backward-compatible `eventType`. PTT start schema reconciled with `session_id`, `ptt_start_ms`, nullable `ptt_channel`. |
| 2026-02-28 | 2.2 | **Complete** | Partials wired: `SpeechHandle::subscribe_partials()` → Tauri event `recognition-partial` in PTT event loop. `ux_events.rs` module created with fire-and-forget `emit_ux_event()`. |
| 2026-02-28 | 2.3 | **Complete** | 3 JSON schemas created (`ui-event-recognition-partial`, `ui-event-ptt-session`, `ui-event-ux`). TypeScript discriminated union types in `launcher/src/types/ux-events.ts`. |
| 2026-02-28 | 2.4 | **Complete** | Per-action UX events: `recognition_final`, `fallback_engaged`, `tool_dispatched`, `tool_blocked`, `tool_completed` emitted via aggregate `ux-event` channel. `DispatchOutcome::Blocked` variant added. |
| 2026-02-28 | 2.5 | **Complete** | PTT lifecycle: `ptt_session_begin` on press, `ptt_session_end` after recognition events on release. `PttSessionState` tracks session between press/release. |
| 2026-02-28 | 2.6 | **Complete** | `TranscriptCategory::LocalRecognition` added. Optional fields (`confidence`, `recipient_class`, `session_id`, `intent_id`) with `skip_serializing_if`. Schema updated. |
| 2026-02-28 | P1 cleanup | **Complete** | `FinalizationContext` struct replaces 7-param functions. Overlay `trace_id` test added. `wiring.rs` expect→? cleanup. |
| 2026-02-28 | Phase 2 | **Complete** | All exit criteria met. Code review: APPROVED (1 HIGH, 3 MEDIUM fixed). Runtime panic fix (tokio context in Tauri setup). |
| 2026-02-28 | Bugfix | **Complete** | Pre-existing runtime panic fixed: added tokio `Runtime` + `enter()` guard in `main()` so `Handle::current()` works in Tauri `setup` callback. |
| 2026-02-28 | 3.1a | **Complete** | Migration strategy decided: incremental with typed SDK modules per domain. Audit of ~33 `invoke()` call sites across components. |
| 2026-02-28 | 3.1b | **Complete** | All 33 `invoke()` calls migrated to typed SDK modules: `audioApi.ts` (9), `pttApi.ts` (6), `processApi.ts` (5), `settingsApi.ts` (5), `testRecognitionApi.ts` (6), `vrApi.ts` (4). Barrel export via `core/index.ts`. Zero `invoke()` outside `core/`. tsc clean, vitest 39/39. |
| 2026-02-28 | 3.2 | **Complete** | Four pilot-facing views built: VoiceHudView (PTT status, live partials, recognition history), RadioPanelView (radio grid, contact roster, mission info), ActionFeedbackView (tool dispatch/complete/blocked correlation by traceId), SystemHealthView (process/audio/PTT/core polling). Three hooks: `useUxEvents`, `usePttSession`, `useRecognitionPartials`. |
| 2026-02-28 | 3.3 | **Complete** | VR trait-gate: `AtlasRenderer` trait + `HeadlessAtlasRenderer` stub, `OverlayPublisher` trait + `NullPublisher` stub. `VrBridge` uses `Box<dyn Trait>` with `with_components()` constructor. `#[cfg(windows)]` removed from module declarations. 38/38 kiki-vr tests, 73/73 + 10 integration kiki-vr-compositor tests pass cross-platform. |
| 2026-02-28 | Phase 3 | **Complete** | All exit criteria met. Code review: APPROVED (1 HIGH, 5 MEDIUM, 2 LOW found; 5 fixed). |
| 2026-02-28 | 3.x Bugfix | **Complete** | Two runtime bugs fixed after live DCS testing: (1) `CommsState` TypeScript types didn't match Rust JSON shapes — `mission`/`player` are objects not strings, `Recipient` fields corrected. (2) Conditional rendering unmounted event hooks when tabs switched — lifted `useUxEvents`, `usePttSession`, `useRecognitionPartials` to App.tsx level so subscriptions survive tab switches. Verified: tsc clean, vitest 39/39, clippy clean. |

### Phase 1 Review Findings

| Severity | Finding | Location | Status |
|----------|---------|----------|--------|
| MEDIUM | `#[allow(clippy::too_many_arguments)]` added to `finalize_command_session` and `finalize_universal` (7 params each) | `src/core/speech/finalizer.rs:41, 159` | **Resolved** — `FinalizationContext` struct introduced in Phase 2 P1 cleanup task |
| LOW | Missing overlay unit test from plan's suggested test strategy (render_subtitle with trace_id) | `src/core/overlay.rs` | **Resolved** — overlay `trace_id` test added in Phase 2 P1 cleanup task |
| LOW | `expect()` calls on AudioMixer/SfxBank init in RuntimeWiring::new() | `src/ui-desktop/wiring.rs:115, 118` | **Resolved** — converted to `map_err()` + `?` in Phase 2 P1 cleanup task |

### Phase 2 Review Findings

| Severity | Finding | Location | Status |
|----------|---------|----------|--------|
| HIGH | Tauri event channels used per-event names instead of aggregate channels from plan | `ux_events.rs`, `event_loop.rs` | **Fixed** — aligned to `ux-event` and `ptt-session` aggregate channels |
| MEDIUM | `DispatchedWithParameter` produced empty `raw_transcript` | `ux_events.rs` | **Fixed** — uses `parameter` value |
| MEDIUM | `ptt_session_end` emitted before recognition events | `event_loop.rs` | **Fixed** — deferred after `emit_recognition_ux_events()` |
| MEDIUM | `eprintln!` instead of `log::warn!` in `emit_ux_event` | `ux_events.rs` | **Fixed** — uses `log::warn!` |
| LOW | Unnecessary `#[allow(dead_code)]` on `mod ux_events` and `create_stub_channel_context` | `main.rs`, `event_loop.rs` | **Fixed** — annotations removed |

### Phase 3 Review Findings

| Severity | Finding | Location | Status |
|----------|---------|----------|--------|
| HIGH | Ring buffer index drift — `processedCount` monotonically increases but array capped at 100 via shift(), causing events to stop processing after 100 entries | `ActionFeedbackView.tsx` | **Fixed** — replaced with `lastObservedAt` timestamp tracking |
| MEDIUM | `useUxEvents` creates new array on every event via `[...prev, event.payload]` + `shift()` | `useUxEvents.ts` | **Fixed** — uses `prev.length >= MAX_EVENTS ? [...prev.slice(1), event.payload] : [...prev, event.payload]` |
| MEDIUM | `unsafe impl Send` safety comment was misleading for `WindowsAtlasRenderer` | `atlas.rs` | **Fixed** — updated safety comment |
| MEDIUM | No test coverage for new hooks and views | Various | Acknowledged — hooks are thin wrappers over Tauri `listen()`; views tested via live integration |
| LOW | Duplicate `import type` from same module in TranscriptView | `TranscriptView.tsx` | **Fixed** — merged into single import |
| LOW | Missing `useMemo` for filtered arrays derived from `uxEvents` | `VoiceHudView.tsx` | **Fixed** — wrapped `recognitionFinals` and `fallbacks` in `useMemo` |

### Phase 3 Runtime Bugfix Findings

| Severity | Finding | Location | Status |
|----------|---------|----------|--------|
| HIGH | TypeScript `CommsState` types don't match Rust JSON shapes — `mission`/`player` defined as `string \| null` but Rust serializes as objects (`MissionContext`, `PlayerInfo`); `RecipientInfo` had wrong field names (`category`, `frequency_khz`) | `coreApi.ts`, `RadioPanelView.tsx` | **Fixed** — added `MissionContext`, `PlayerInfo` interfaces, corrected `RecipientInfo` to match Rust `Recipient` struct fields |
| HIGH | Conditional rendering `{activeTab === "x" && <View />}` unmounts hooks when tab not active — fire-and-forget Tauri events lost permanently | `App.tsx`, `VoiceHudView.tsx`, `ActionFeedbackView.tsx` | **Fixed** — lifted `useUxEvents`, `usePttSession`, `useRecognitionPartials` to App.tsx; views accept data as props |

### Phase 4 Progress

| Date | Task | Status | Notes |
|------|------|--------|-------|
| 2026-03-01 | 4.1 | **Complete** | `AudioHealthSnapshot` struct in `speech/metrics.rs`, `health_snapshot()` on `AudioCapture` (Relaxed atomics for diagnostic reads), `GET /v1/debug/metrics` endpoint, `audio` field on `UnifiedStateResponse`, SystemHealthView "Audio Level" + "Audio Drops" checks. 7 new vitest tests, 46/46 total. |
| 2026-03-01 | 4.2 | **Complete** | Channel Rules ADR (`docs/adr/adr-006-channel-assignment-rules.md`) with 5 MUST-level normative rules verified against code. Module doc comment in `ptt/channel.rs` cross-references the ADR. |
| 2026-03-01 | 4.3 | **Complete** | VR recognition/dispatch overlays: `overlay_tx` (`broadcast::Sender<OverlayPayload>`) threaded into `PttEventLoopContext`, wired in `wiring.rs`. Recognition partial → `Subtitle("[Recognizing] ...")`, session-end → `[Matched]`/`[No Match]`/`[Error]` overlays. `overlay_for_outcome()` helper extracted. 7 new tests. |
| 2026-03-01 | 4.4 | **Complete** | OpenXR quad_math C++ extraction: `quad_math.h`/`quad_math.cpp` with pure `compute_quad_layers()` function (zero D3D11/OpenXR deps). `rebuild_quad_layers()` refactored to delegate. 6/6 C++ unit tests (single widget, multi-slice, invisible skip, zero widgets, max cap, radius fallback). |
| 2026-03-01 | 4.5 | **Complete** | VR pipeline integration: `CapturingPublisher` test helper using `Arc<Mutex<Option<LayoutDescriptor>>>`, 15 integration tests covering all `OverlayPayload` variants, auto-dismiss, UV non-overlap, widget kinds. Bug fix in `enforce_global_cap` break logic. |
| 2026-03-01 | Phase 4 | **Complete** | All exit criteria met: clippy clean, cargo test all pass (169 tests), tsc clean, vitest 46/46. Code review: APPROVED (0 CRITICAL, 0 HIGH, 2 MEDIUM, 3 LOW found; all 5 fixed). |

### Phase 4 Review Findings

| Severity | Finding | Location | Status |
|----------|---------|----------|--------|
| MEDIUM | `Ordering::Relaxed` on `ptt_active` in `health_snapshot()` inconsistent with `Acquire` elsewhere — intentional for diagnostic snapshot but undocumented | `audio/capture.rs` | **Fixed** — added doc comment explaining Relaxed is intentional for non-critical diagnostic reads |
| MEDIUM | Test logic duplication — overlay tests re-implement the same match arms as production code | `ptt/event_loop.rs` | **Fixed** — extracted `pub(crate) fn overlay_for_outcome()` helper; tests call production helper directly |
| LOW | Uncommented bug fix in `enforce_global_cap` (`else if k > 0 { break; }` → `else { break; }`) | `vr_bridge.rs` | **Fixed** — added descriptive comment: "All zones exhausted; remaining capacity unused." |
| LOW | `debug_metrics_handler` exposes internal source keys (`vosk`, `xai`) — risk of coupling if promoted to non-debug path | `api/server.rs` | **Fixed** — added doc comment warning against promoting to non-debug path without field renaming |
| LOW | `as any` casts in SystemHealthView test mock setup | `SystemHealthView.test.tsx` | **Fixed** — replaced `null as any` with `null as never` |
