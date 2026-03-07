# UX Overhaul Roadmap

> **Date:** 2026-03-05
> **Status:** In Progress (Phases 0, 1A, 1B, 2, 3, 4, 5.1 complete)
> **Target:** VR-first experience; architecture before features
> **Source:** [ux-improvement-report.md](../design/ux-improvement-report.md),
> [ux-improvement-report-addendum.md](../design/ux-improvement-report-addendum.md)
> **Reviewed by:** Architect (APPROVE WITH CHANGES), Critic (APPROVE WITH CHANGES)

## Guiding Principles

1. **VR-first.** The pilot's primary experience is inside the headset. Desktop is a configuration
   and debugging tool, not the product.
2. **Architecture before features.** Fix data flow, state management, and broken plumbing before
   building new UI. Every feature built on a broken foundation compounds the problem.
3. **Fix lies before adding truths.** Settings that don't work, status that always says "OK",
   silent failures — these erode trust faster than missing features.
4. **Smallest change that unblocks the most.** Prefer wiring existing backend capabilities to
   building new systems.
5. **Ship visible value early.** Infrastructure phases should include at least one user-visible
   improvement so pilots see progress.

---

## Phase Overview

| Phase | Name | Focus | Effort | Blocking |
|-------|------|-------|--------|----------|
| 0 | Correctness Fixes | Fix broken promises and lying UI | Small | **Complete** |
| 1A | Data Flow Core | Poll → push, state stores | Medium-Large | **Complete** |
| 1B | Persistence & UX Polish | Event log, save patterns, toasts, retry | Medium | **Complete** |
| 2 | VR Overlay Polish | Style overrides, DND, animations, profiles | Medium-Large | **Complete** |
| 3 | VR Overlay Expansion | Audio earcons, accessibility, widget extensibility | Medium-Large | **Complete** |
| 4 | Desktop Reorganization | Sidebar, launch readiness, timeline | Medium | **Complete** |
| 5 | Long-Term Architecture | Headless core, multi-consumer SHM | Large | 5.1 Complete |

Phase 1A and 1B can run in parallel. Phases 2 and 4 can run in parallel after Phase 1A.
Phase 2.1 and 2.3 only depend on Phase 0 (not Phase 1) and can start early for quick VR wins.

```
                       ┌──► Phase 2.1, 2.3 (VR quick wins, need only Phase 0)
                       │
Phase 0 ──┬──► Phase 1A ──┬──► Phase 2 (remaining) ──► Phase 3
           │               │
           │               └──► Phase 4
           │
           └──► Phase 1B (parallel with 1A)

           Phase 5 (opportunistic, after Phase 2)
```

---

## Phase 0 — Correctness Fixes (Complete)

> Fix broken promises. No new features — just stop lying to the user.
>
> **Effort:** Small | **Impact:** High (trust) | **Completed:** 2026-03-04

### 0.1 Fix DashboardView "Always OK" Core Service Bug

`DashboardView.tsx` `renderCoreServiceRow()` returns "Running (in-process)" in every switch
branch including `Failed`. A crashed core reports as healthy.

- **Files:** `launcher/src/components/views/DashboardView.tsx`
- **Work:** Fix the switch statement to report actual status; add a visual error state
- **Acceptance:** Core service crash shows as "Failed" in the dashboard

### 0.2 Hide Broken Style Overrides UI

`VrBridge::with_components()` ignores `settings.style_overrides` entirely. The "Advanced Styling"
expander in VR settings collects data that is never applied.

- **Files:** `launcher/src/components/settings/VrOverlaySettings.tsx`
- **Work:** Hide the Advanced Styling section behind a feature flag or remove it. Add a comment
  linking to the Phase 2 task that wires it up
- **Acceptance:** No UI element promises style customization that doesn't work

### 0.3 Remove Deprecated "Preview Config" Button

Calls `launch_preview_config` which returns `Err("launch_preview_config is deprecated...")` —
a deprecated error stub with a dead UI button.

- **Files:** `launcher/src/components/settings/VrOverlaySettings.tsx`,
  `src/ui-desktop/commands/vr.rs`
- **Work:** Remove button from UI, remove dead command from backend
- **Acceptance:** No dead buttons in the UI

### 0.4 Fix Channel Drop Silent Failures

`VrOverlayHandle::send()` uses `try_send()` on a bounded channel (64). Drops are silent — no
logging at the call site.

- **Files:** `crates/kiki-vr/src/handle.rs`
- **Work:** Add `tracing::warn!` on `TrySendError::Full`, include queue length
- **Acceptance:** Channel overflow produces a log entry; can be surfaced later in System Health

### 0.5 Header Status Pills — Differentiate Expected vs Error States

Status pills show red for expected conditions (DCS not launched yet), training pilots to
ignore the status bar entirely. This is the same class of trust-erosion bug as 0.1.

- **Files:** `launcher/src/components/layout/GlobalHeader.tsx`
- **Work:** Add a "waiting" state (neutral/dim) for services that haven't connected yet.
  Red only for services that were connected and lost connection
- **Acceptance:** Opening the app before DCS shows neutral "Waiting" pills, not a wall of red

---

## Phase 1A — Data Flow Core (Complete)

> Convert polling to push. Extract state stores. This is architecture work that benefits both
> desktop and VR surfaces equally — foundational plumbing, not VR-specific.
>
> **Effort:** Medium-Large | **Impact:** High (foundational) | **Completed:** 2026-03-04
>
> **Parallelism:** 1.1 and 1.2 are loosely coupled — 1.2 can begin structurally (create stores,
> move existing hook-based state) before 1.1 is complete, then wire push events into stores.

### 1.1 Convert Server-Authoritative State from Poll to Push

The frontend has 6 polling loops generating ~25 IPC round trips per second. The backend already
pushes transcript, agent status, and overlay events via `emit()`. Extend this pattern to all
server-authoritative state.

**New Tauri event channels:**

| Channel | Trigger | Replaces |
|---------|---------|----------|
| `world-model-changed` | Emitted on `CoreRuntime` revision increment | 2s `get_core_state` poll in App.tsx |
| `ptt-state-changed` | Emitted on PTT state transitions | 200ms `get_ptt_state` poll in App.tsx |
| `audio-health` | Emitted at 10Hz when capture is active, 1Hz when idle | 200ms `get_audio_capture_status` poll + 50ms `get_audio_input_level` poll |
| `process-status-changed` | Emitted on process start/stop/crash | 2s `get_process_status` poll in App.tsx |

- **Files (backend):** `src/ui-desktop/wiring.rs`, `src/runtime/mod.rs`,
  `src/ui-desktop/commands/status.rs`, `src/ui-desktop/commands/audio.rs`
- **Files (frontend):** `launcher/src/App.tsx`, `launcher/src/components/audio/AudioPttTab.tsx`,
  `launcher/src/components/views/SystemHealthView.tsx`
- **Pattern:** Follow existing `wire_tauri()` event forwarding in `wiring.rs:583-745`.
  The `CoreRuntime` already tracks a `revision` counter. `ActiveTx` already uses `watch` channels.
  Note: `CoreRuntime` does not hold an `AppHandle` — a watcher task in `wire_tauri()` must
  bridge the revision counter (or a new `broadcast` channel) to Tauri `emit()` calls
- **Audio level granularity:** The 50ms `get_audio_input_level` poll (used for real-time level
  meters in AudioPttTab) needs ~20Hz for smooth visualization. The `audio-health` channel at
  10Hz covers status but the level meter may need a dedicated higher-frequency sub-channel or
  accept a slightly coarser update rate. Design decision: start with 10Hz and evaluate visual
  smoothness before adding a separate channel
- **Rollback plan:** Polling and push can coexist during the transition. If push introduces
  timing regressions (events before component mount, race conditions), polling can be restored
  from version control. The migration path is: add event channels → add frontend listeners →
  verify parity → remove polling loops
- **Acceptance:** Zero `setInterval` calls remain in App.tsx. All server state arrives via
  Tauri event subscriptions. Frontend CPU usage measurably drops at idle

### 1.2 Extract Frontend State into Domain Stores

Replace App.tsx god component (~20 state vars, all prop-drilled) with 3 zustand stores:

```
useWorldStore    — server state (coreState, processStatus, pttState, audioHealth)
                   Fed by push events from 1.1
useSessionStore  — event streams (uxEvents, pttSessions, partials, transcript, agentStatus)
                   Fed by existing Tauri event hooks
useUiStore       — local UI (activeTab, loading, modals, devPttOverrides)
                   Pure client state
```

- **Files:** `launcher/src/App.tsx` (refactor), new `launcher/src/stores/` directory
- **Work:** Create 3 store files, move state + subscription logic from App.tsx into stores,
  replace prop drilling with `useWorldStore()` / `useSessionStore()` hooks in child components.
  Clean up unused `devPttOverrides` prop threading (dead code across 4+ files, 15 occurrences)
- **Acceptance:** App.tsx contains no server-state variables, no polling intervals, and no
  prop drilling of server state. Each view component subscribes to its own data via store hooks

---

## Phase 1B — Persistence & UX Polish (Complete)

> Backend event persistence, consistent save UX, and user-visible error surfacing.
> Can run in parallel with Phase 1A.
>
> **Effort:** Medium | **Impact:** Medium | **Completed:** 2026-03-04
>
> **Internal dependency:** 1.4 requires 1.5. All other items are independent.

### 1.3 Backend-Owned Session Event Log (Stub)

The 100-message ring buffer in React state is volatile. Move event storage to the backend.

> **Note:** The current `EventLogger` in `CoreRuntime` is a `println!` stub, not an extendable
> logger. This task replaces it with a real persistence layer.

- **Files (backend):** `src/runtime/mod.rs` (replace EventLogger), new `src/core/session_log.rs`
- **Work:**
  - Backend: Replace `EventLogger` stub with a structured append-only JSONL writer, one file
    per session (`data/sessions/{timestamp}.jsonl`). Index by timestamp and event kind
  - The query API (`get_session_events(filter, offset, limit)`) is deferred to Phase 4.3
    when the Unified Timeline UI is built — avoid building infrastructure that sits idle
  - Frontend: Increase ring buffer to 1000 for now; full pagination comes in Phase 4.3
- **Acceptance:** Session events are persisted to disk. Events survive app restart.
  JSONL files are human-readable and can be grep'd for debugging

### 1.4 Standardize Save Patterns

Three different save patterns exist: auto-save on Enter (general settings), manual button (audio),
separate button (VR).

- **Files:** `launcher/src/components/settings/SettingsTab.tsx`,
  `launcher/src/components/audio/AudioPttTab.tsx`,
  `launcher/src/components/settings/VrOverlaySettings.tsx`
- **Work:** Standardize on auto-save with debounce (500ms) + toast confirmation
- **Prerequisite:** Error toast system (1.5)
- **Acceptance:** All settings auto-save consistently. User sees confirmation feedback

### 1.5 Error Toast/Notification System

Errors go to `console.error` — the user sees nothing.

- **Files:** `launcher/src/App.tsx`, new toast provider component
- **Work:** Add a toast provider (can use existing `Overlay` component as a base). Replace
  `console.error` calls in API modules with toast dispatches. Surface connection failures,
  save errors, channel drops
- **Acceptance:** Every user-facing error produces a visible toast. No silent failures in
  normal operation

### 1.6 Connection Retry with Reconnection State

Toasts (1.5) are fire-and-forget notifications. Connection loss needs a persistent
"Reconnecting..." state with automatic retry, not just a toast.

- **Files:** `launcher/src/core/coreApi.ts`, `launcher/src/core/audioApi.ts`,
  `launcher/src/components/layout/GlobalHeader.tsx`
- **Work:** Add exponential backoff retry logic for DCS and audio connections. Show a
  persistent "Reconnecting..." indicator (distinct from the status pills) with a manual
  "Retry Now" action. Auto-clear when connection is restored
- **Prerequisite:** Phase 0.5 (status pills have waiting/error distinction)
- **Acceptance:** DCS disconnect mid-flight triggers automatic reconnection attempts.
  Pilot sees persistent "Reconnecting..." state, not just a transient toast

---

## Phase 2 — VR Overlay Polish (Complete)

> Fix VR experience: wire broken plumbing, add immersion features, introduce profiles.
> This is the primary product work.
>
> **Effort:** Medium-Large | **Impact:** High (core product) | **Completed:** 2026-03-05
>
> **Early starts:** 2.1 (style overrides) and 2.3 (animations) depend only on Phase 0.2,
> not on Phase 1. They can start as soon as Phase 0 is complete, delivering visible VR
> improvements while Phase 1 infrastructure is still in progress.

### 2.1 Wire Style Overrides to VrBridge

The backend infrastructure exists but is disconnected. ~30-50 lines of wiring + hex-to-RGBA
conversion. Unhide the Advanced Styling UI (hidden in Phase 0.2) once wired.

- **Files:** `crates/kiki-vr/src/vr_bridge.rs` (wire overrides in `with_components()` and
  `update_settings()`), `crates/kiki-vr/src/vr_settings.rs` (add conversion methods)
- **Work:** In `VrBridge::with_components()`, after `let style = preset.base_config();`, apply
  `settings.style_overrides` via `StyleConfig::with_overrides()`. Add `hex_to_rgba()` conversion
  for `StyleOverridesConfig` → `StyleOverrides`. Follow the existing pattern in
  `crates/kiki-vr-compositor/src/config.rs:152` (`StyleOverridesJson::to_style_overrides()`)
- **Schema alignment decision (must resolve before coding):** `StyleOverridesConfig` has 8
  fields (generic: `padding_px`, `bg_color`, `opacity`). `StyleOverrides` has 19 fields
  (per-widget: `subtitle_font_size`, `card_padding`, etc.). Options:
  - (a) Expand `StyleOverridesConfig` to match `StyleOverrides` field-for-field (full power, more UI)
  - (b) Keep `StyleOverridesConfig` small with mapping rules (e.g., `padding_px` applies to all
    three padding fields, `bg_color` applies to both background fields) (simpler UI, less control)
  - **Recommended:** Option (b) for now — keep the user-facing schema simple. Power users
    can get full control in a future "expert mode"
- **Prerequisite:** Phase 0.2 (unhide the UI once wired)
- **Acceptance:** Changing subtitle font size in settings produces a visibly different subtitle
  in the atlas. Preview reflects changes in real time. Schema mapping documented in code comments

### 2.2 Flight-Phase Overlay Gating (DND Mode)

VrBridge is currently write-only with no awareness of flight phase. The world model already
tracks `flight_phase`. The `watch` channel pattern is already used for `ActiveTx`.

- **Files:** `crates/kiki-vr/src/handle.rs`, `crates/kiki-vr/src/vr_bridge.rs`,
  `src/ui-desktop/wiring.rs`
- **Cross-crate dependency:** `kiki-vr` currently has zero references to `FlightPhase`
  (confirmed by grep). Options:
  - (a) Add `kiki-core` as a dependency of `kiki-vr` (simple but tight coupling)
  - (b) Define a shared `FlightPhase` enum in a common crate (cleaner but more crates)
  - (c) Use a primitive `watch<u8>` channel with phase-to-integer mapping (no coupling, less type safety)
  - **Recommended:** Option (a) — `kiki-vr` already depends on `kiki-vr-compositor` which is
    project-specific; adding core as a dep is consistent
- **Work:**
  - Pass a `watch::Receiver<FlightPhase>` into `VrOverlayHandle`
  - Integrate watch into the dedicated VR thread's event loop (`handle.rs:125-157`) alongside
    the existing `mpsc::sync_channel` recv
  - In the VR thread, check phase before routing non-warning payloads to zones
  - Add `dnd_phases: Vec<FlightPhase>` to `VrSettings` (default: `[Approach, Landing]`)
  - **DND queue design:** When suppressed, non-warning payloads are queued in a bounded
    `VecDeque` (max 16 items). On phase exit, replay queued items that haven't exceeded their
    original `dismiss_ms` timer. Expired items are discarded silently. Queue overflow drops
    oldest item (FIFO). Warnings always bypass the queue
- **Prerequisite:** Phase 1A.1 (push-based world state provides flight phase)
- **Acceptance:** Subtitles and comms cards do not appear during approach/landing. Warnings
  still appear. Queued messages replay after phase exit. Expired messages are discarded

### 2.3 Widget Animations — Fade In, Instant Dismiss

The UX review reversed the original recommendation: fade-in on appearance (200ms), immediate
dismiss with brief acknowledged flash (50-100ms brighten then cut). Slow fade-out draws the eye
to departing content in VR — the opposite of what we want.

> **Motion sickness note:** Only opacity animation is used. Positional animation (slide, scale,
> bounce) in VR creates perceived motion in 3D space and is a motion sickness vector. Avoided.

- **Files:** `crates/kiki-vr-compositor/src/widgets.rs`, `crates/kiki-vr/src/vr_bridge.rs`
- **Work:** Add `opacity` field to widget state with a time-based ramp. On appear: 0→1 over
  200ms. On dismiss: 1→1.2→0 over 100ms (brief flash then cut). Atlas renderer applies opacity
  as alpha multiplier
- **Prerequisite:** Phase 0 only (no Phase 1 dependency)
- **Acceptance:** Widgets appear smoothly. Widgets dismiss crisply without lingering

### 2.4 VR Overlay Profiles

Two-tier configuration: preset profiles for most users, advanced expander for power users.

- **Files (backend):** `crates/kiki-vr/src/vr_settings.rs` (new `VrProfile` struct),
  `src/ui-desktop/commands/vr.rs` (new `switch_vr_profile` command)
- **Files (frontend):** `launcher/src/components/settings/VrOverlaySettings.tsx`
- **Work:**
  - Backend: `VrProfile` wrapping `VrSettings` + name + description. `ProfileStore` persisting
    as `Vec<VrProfile>` + `active_profile_index` in settings
  - Built-in profiles: Minimal (subtitle only, 3s dismiss), Standard (subtitle + comms),
    Full HUD (all widgets, carrier ops optimized), Custom (user-saved)
  - Frontend: Profile selector as the primary VR config UI. Current zone/cylinder settings
    move behind "Customize" expander
- **Prerequisite:** 2.1 (style overrides must work before profiles reference them)
- **Acceptance:** Pilot can switch profiles with one click. Profile change takes effect
  immediately in preview and VR

### 2.5 Urgency-Based Opacity Model

Vary overlay opacity by message severity instead of uniform opacity.

| Severity | Opacity | Examples |
|----------|---------|----------|
| Warning/Error | 100% | "RADIO 2 OFF", system errors |
| Confirmation | 70% | "Startup Approved", intent confirmed |
| Info | 50% | Partial transcript, status updates |
| Ambient | 30% | Checklist (after initial display) |

- **Files:** `crates/kiki-vr-compositor/src/widgets.rs`, `crates/kiki-vr/src/vr_bridge.rs`
- **Work:** Add `severity: OverlaySeverity` to `VrWidget`. Map `OverlayPayload` fields to
  severity levels. Atlas renderer applies severity-based alpha
- **Acceptance:** Warnings are visually dominant. Info messages are unobtrusive. The pilot's
  eye naturally goes to the most important overlay

### 2.6 VR Overlay Health Check

Verify the shared memory region is being consumed. Currently the producer writes regardless of
whether a consumer exists.

- **Files:** `crates/kiki-vr/src/handle.rs`, `crates/kiki-vr-compositor/src/shmem.rs`,
  `openxr-layer/src/shmem_reader.cpp` (consumer-side heartbeat write)
- **Work:** The SHM header already has a heartbeat counter. Add a consumer-side heartbeat
  (OpenXR layer writes a response heartbeat). Producer checks consumer heartbeat staleness.
  Surface "VR overlay: connected / disconnected" in System Health
- **Risk:** Requires modifying the C++ OpenXR layer DLL (separate CMake build system).
  Cross-language change
- **Acceptance:** System Health shows whether the OpenXR layer is actively consuming the overlay

---

## Phase 3 — VR Overlay Expansion (Complete)

> New VR capabilities after the foundation is solid.
>
> **Effort:** Medium-Large | **Impact:** Medium | **Completed:** 2026-03-05

### 3.1 Audio Earcons for VR Feedback

Sub-100ms audio signals accompanying overlay events — the pilot doesn't need to look at the
overlay to know their command was heard.

- Recognition confirmed: one clean tone
- Intent blocked: distinct two-tone
- Warning-severity: urgent audio cue

- **Files:** New `src/core/earcons.rs`, `src/ui-desktop/wiring.rs`
- **Work:** Ship 3-5 short WAV assets. Play via the existing audio output device on overlay
  events. Volume controlled by a new "Earcon Volume" lane in audio settings
- **Acceptance:** Pilot hears confirmation without shifting visual focus. Earcons respect
  system volume and can be disabled

### 3.2 VR Accessibility — Shape Coding and Angular Font Sizing

- Add shape indicators alongside color for status (circle=OK, triangle=warning, X=error) to
  support color-blind users (~8% of male population, worsened by HMD lens color shift)
- Expose font size as perceived angular size ("readable at a glance" / "fine print") rather
  than raw pixel values in atlas space

- **Files:** `crates/kiki-vr-compositor/src/atlas.rs`, `launcher/src/components/settings/VrOverlaySettings.tsx`
- **Acceptance:** Status is conveyed without relying solely on color. Font size slider maps to
  meaningful perceived sizes

### 3.3 VR Zone Visualizer — FOV Preview

Replace the 300x300px square grid with a 16:9 landscape viewport simulating HMD field of view,
with a faint horizon line indicating where zones fall relative to eye level.

- **Files:** `launcher/src/components/settings/VrOverlaySettings.tsx`
- **Acceptance:** Zone placement intuition matches what the pilot sees in the headset

### 3.4 Widget Extensibility — WidgetRenderer Trait

Current `VrWidget` enum is closed (3 types). Adding a widget requires touching the enum, atlas
renderer, bridge, and layout engine.

- **Files:** `crates/kiki-vr-compositor/src/widgets.rs`, `crates/kiki-vr-compositor/src/atlas.rs`
- **Work:** Define a `WidgetRenderer` trait with `render()`, `kind_id()`, `default_zone()`.
  Convert existing 3 widget types to trait implementations. New widgets can be added without
  modifying the core enum
- **Acceptance:** A new widget type can be added by implementing one trait without touching
  existing widget code

---

## Phase 4 — Desktop Reorganization (Complete)

> Improve the desktop experience for settings and debugging. Lower priority than VR.
>
> **Effort:** Medium | **Impact:** Medium (desktop is secondary) | **Completed:** 2026-03-05

### 4.1 Sidebar Grouping with Section Headers

Replace flat 9-tab sidebar with 3 grouped sections: PRE-FLIGHT, SETTINGS, MONITOR & DEBUG.

- **Files:** `launcher/src/components/layout/Sidebar.tsx`, `launcher/src/App.tsx`
- **Work:** Add section dividers with labels. Collapse MONITOR section when all systems are
  pre-flight. Add keyboard shortcuts (Ctrl+1–9)
- **Prerequisite:** Phase 1A.2 (state stores — sidebar needs flight state awareness)
- **Acceptance:** Sidebar has visual hierarchy. Keyboard navigation works

### 4.2 Launch Readiness as Home Screen

The pre-flight check should be the first thing the pilot sees, not a tab in a sidebar. Full-window
dashboard with clickable status items that deep-link to relevant settings.

- **Files:** `launcher/src/components/views/SystemHealthView.tsx` (evolve into home screen),
  `launcher/src/App.tsx`
- **Work:** Inline audio level preview, one-click mic test, active VR profile display,
  "Minimize to Tray" button. Each status item is clickable and opens the relevant setting
  as a drawer
- **Prerequisite:** Phase 1A.1 (push-based health data), Phase 1B.5 (toast system)
- **Acceptance:** App opens to Launch Readiness. All-green state has a clear "go fly" action

### 4.3 Unified Session Timeline

Merge VoiceHudView, ActionFeedbackView, and TranscriptView into a single chronological view
with filter chips and search.

- **Files:** New `launcher/src/components/views/SessionTimelineView.tsx`
- **Work:** Single view consuming `useSessionStore`. Filter chips (Voice / Comms / Actions /
  System). Text search. Trace ID linking. Export to JSON. Add the `get_session_events(filter,
  offset, limit)` query API to the backend (deferred from Phase 1B.3)
- **Prerequisite:** Phase 1B.3 (backend event log), Phase 1A.2 (session store)
- **Acceptance:** Pilot can answer "what happened when I said X?" from a single view. Search
  finds events by intent, recipient, or error message

### 4.4 Callability Panel — "What Can I Say?"

Surface the existing `list_capabilities` backend API as a real-time panel showing available
commands, blocked commands with reasons, and cooldown timers.

- **Files:** New `launcher/src/components/views/CallabilityView.tsx`,
  `launcher/src/core/coreApi.ts`
- **Prerequisite:** Phase 1A.1 (push-based world state — callability changes with flight phase)
- **Acceptance:** Pilot sees which intents are available right now. Blocked intents show why

---

## Phase 5 — Long-Term Architecture

> Opportunistic improvements that enable future product directions.
>
> **Effort:** Large | **Impact:** Medium (unlocks future)

### 5.1 Headless Core Mode (Complete)

Separate "running the flight assistant" from "displaying the UI." A pilot in VR-only mode
should not need the desktop window.

- **Work:** Extracted runtime services (audio, PTT, bridge, settings, supervisor, wiring) from
  the `kiki-desktop` crate into a new `kiki-runtime` crate with feature-gated hardware
  dependencies (`audio-hardware`, `gamepad`). Created a separate `kiki-headless` crate for
  the headless binary, avoiding a Cargo dependency cycle. `RuntimeEventBus` trait with unified
  `RuntimeEvent` enum provides headless observability via `LoggingEventBus`. `VrSettingsCompat`
  gives stable cross-platform type shape. See [ADR-005](../adr/adr-005-headless-core-mode.md)
- **Acceptance:** `kiki-headless` runs core + audio + PTT + speech + VR overlay without a
  desktop window. `cargo check -p kiki-runtime --no-default-features` compiles without
  native C libraries. `kiki-core` has zero new dependencies
- **Completed:** 2026-03-06

### 5.2 Multi-Consumer SHM

The SPSC triple-buffer means Preview and OpenXR layer cannot run simultaneously. Redesign for
multi-consumer (known issue in roadmap README).

- **Work:** Either: multiple named SHM regions (one per consumer), or a broadcast ring buffer
  with consumer cursors
- **Acceptance:** Preview and OpenXR layer can run simultaneously without data loss

### 5.3 First-Run Onboarding Wizard

Guided 3-step setup on first launch: microphone selection with live level → PTT binding with
live capture → VR profile selection. Detectable by absence of settings file.

- **Note:** Ranked here rather than earlier because the VR-first audience is technically
  sophisticated. Nice to have, not blocking
- **Acceptance:** First launch guides the user to a working configuration. Launch Readiness
  shows green after completing the wizard

---

## Non-Goals (Explicitly Deferred)

These are good ideas from the review that are not on this roadmap:

| Item | Reason for Deferral |
|------|---------------------|
| Compact always-on-top flying-mode window | Desktop-focused; VR pilots don't use a second monitor |
| Typography overhaul (condensed sans + monospace) | Cosmetic; doesn't affect VR |
| Semantic color discipline | Cosmetic; partially addressed by urgency opacity (2.5); full overhaul defers to Phase 4 |
| Command palette (Ctrl+K) | Power user feature; low priority with sidebar grouping |
| Desktop-to-VR transition ritual | Requires VR session detection; OpenXR layer install script exists but auto-detection is not wired |
| Post-flight review as learning tool | Requires persistent event log (Phase 1B.3) + significant UI; defer to after Phase 4.3 |
| Gaze-aware opacity modulation | Requires gaze tracking API from HMD; long-term research |
| Footer micro-timeline ticker | Nice refinement; can fold into Phase 4 |
| Contextual inline settings drawers | Nice UX pattern; can fold into Phase 4.2 |
| Inline style cleanup (CSS modules) | Cosmetic; no functional impact; defer to Phase 4 |
| Volume migration guard (`rawIn > 1.0` heuristic) | Low priority one-time fix; opportunistic |
| "Quick Look" crisis-mode view for mid-flight alt-tab | Nice concept; requires design work; can fold into Phase 4.2 |

---

## Dependencies on Existing Planned Work

| Roadmap Item | This Roadmap | Relationship |
|-------------|--------------|--------------|
| Flight Phase Filtering (intent gating) | Phase 2.2 (overlay gating) | Same `flight_phase` data; overlay gating is the VR counterpart |
| StyleOverrides Known Issue | Phase 0.2 + 2.1 | Directly resolves this known issue |
| SPSC Triple Buffer Known Issue | Phase 5.2 | Directly resolves this known issue |

---

## Risk Register

| Risk | Phase | Likelihood | Impact | Mitigation |
|------|-------|------------|--------|------------|
| Phase 1A takes 2x estimated time, blocking Phases 2 and 4 | 1A | Medium | High | Phase 2.1 and 2.3 are unblocked from Phase 1; split 1A/1B allows parallel progress; polling can coexist with push during transition |
| Push events introduce timing bugs (events before mount, races) | 1A | Medium | Medium | Coexistence rollback plan: keep polling code until push is verified; add event channels incrementally |
| Push events need reconciliation (missed events, stale state) | 1A | Low | High | Add a periodic "full sync" event (every 30s) as a safety net alongside push; frontend discards stale data on sync |
| Style override schema mapping creates UX confusion | 2.1 | Low | Medium | Start with simple mapping (option b); document mapping in code; expand later if users request |
| DND queue loses important messages | 2.2 | Low | Medium | Bounded queue (16 items) with FIFO eviction; warnings bypass queue; log discards |
| OpenXR layer C++ modification breaks VR overlay | 2.6 | Medium | High | Test on SteamVR and WMR before merging; keep consumer heartbeat optional (producer warns but doesn't block) |
| EventLogger replacement introduces regressions | 1B | Low | Low | JSONL is append-only — no data loss on crash; old println behavior preserved as fallback log target |

---

## Reference Documents

- [UX Improvement Report](../design/ux-improvement-report.md) — original analysis
- [UX Improvement Report Addendum](../design/ux-improvement-report-addendum.md) — UX + architecture review
- [UI Pipeline Implementation Plan](ui-pipeline/implementation-plan.md) — prior UI work (Phases 1-4, complete)
- [VR Widget Zone Layout](../design/vr-widget-zone-layout.md) — zone grid and theme design
- [ADR-007: Intent Routing and Radio Gating](../adr/adr-007-intent-routing-radio-gating.md) — flight phase filtering and routing rules
