commit 212d780c8d8f3968111557f1fd319a6bb15a0e28
Author: Gwang Yoon Hwang <ryumiel@gmail.com>
Date:   Fri Apr 3 21:38:39 2026

    docs: add desktop UI reorganization roadmap and ADR-015 gauge tuning
    
    Add two new specification documents:
    
    - Desktop UI and API surface reorganization roadmap item covering
      pilot-workflow modes, domain-scoped events, and store split
    - ADR-015 proposing gauge denormalization tuning infrastructure with
      hot-reload LUTs and CLI calibration tooling

diff --git a/docs/roadmap/desktop-ui-and-api-surface-reorganization.md b/docs/roadmap/desktop-ui-and-api-surface-reorganization.md
new file mode 100644
index 0000000..41216d4
--- /dev/null
+++ b/docs/roadmap/desktop-ui-and-api-surface-reorganization.md
@@ -0,0 +1,264 @@
+# Desktop UI and API Surface Reorganization
+
+> **Status:** Planned
+> **Affected areas:** `desktop/`, `crates/kiki-desktop/`, `crates/kiki-api/`, `crates/kiki-runtime/`, `contracts/`
+
+## Goal
+
+Reorganize the desktop UI from a data-category-driven layout into a pilot-workflow-driven layout,
+and split the monolithic state push into domain-scoped event channels so each UI surface subscribes
+only to the data it needs.
+
+## Why This Is A Roadmap Item
+
+The current desktop surface grew organically alongside backend features. Each new data domain
+received its own view, and the unified state blob grew to carry everything in a single push. The
+result works for development and validation, but does not match how a pilot actually uses the
+system: setup → fly → review. Fixing this touches the Tauri event model, the frontend store layer,
+the component tree, and the contract schema surface — enough cross-cutting scope to warrant roadmap
+treatment rather than a single PR.
+
+## Current Status
+
+### What exists today
+
+The desktop frontend has 11 views organized into three sidebar sections (Pre-Flight, In-Flight,
+Monitor & Debug), three Zustand stores (`worldStore`, `sessionStore`, `uiStore`), and 54 Tauri
+commands registered in the backend. The backend pushes state through 13 Tauri event channels plus a
+separate HTTP/SSE surface on port 7201 for external consumers.
+
+### What the investigation found
+
+A full trace of every piece of data exported from backend to frontend — covering all Tauri
+commands, all event channels, all HTTP endpoints, all contract schemas, and the complete runtime
+state propagation chain — revealed the following structural issues.
+
+**1. The UnifiedState monolith.** A single `world-model-changed` event carries the entire
+`UnifiedState` blob: BIOS controls, Lua telemetry, comms context, audio health, derived state,
+and source connectivity. Every source update re-serializes everything, but each view only needs a
+small slice. RadioPanelView only reads `comms`. LaunchReadinessView only reads `status` and
+`audio`. TelemetryView is the only consumer of raw `bios` and `lua` fields.
+
+**2. Duplicate pull/push paths.** Six Tauri commands exist as pull alternatives to push events but
+are never actively called after initialization: `get_audio_capture_status`, `get_ptt_state`,
+`get_process_status`, `get_audio_input_level`, `poll_captured_binding`, and parts of
+`get_core_state`. The pull commands should remain for hydration, but the current mix of "some views
+fetch, some views wait for push" creates inconsistent initialization patterns.
+
+**3. Event channel fragmentation.** Voice interaction data is split across four independent channels
+(`ux-event`, `ptt-session`, `recognition-partial`, `transcript-event`) with no shared envelope.
+The frontend must subscribe to all four and correlate events by `sessionId` or `traceId` manually.
+
+**4. No tier separation.** Development and testing commands (`simulate_ptt`, `run_ptt_smoke`,
+`test_recognition_with_wav`, `list_wav_fixtures`, `log_frontend_error`) sit alongside production
+commands with no visibility gating. Dev-only views (Telemetry raw viewer, Intent Testing, Dashboard
+process grid) occupy the same sidebar as pilot-facing views.
+
+**5. Rich backend data underutilized.** The backend computes flight phase, power state, derived
+altitude and speed, and aircraft type — but the desktop UI only exposes these in the raw JSON
+viewer. The pilot never sees "you are in Cruise at 15,000 ft" in a meaningful, glanceable way.
+
+**6. View layout follows data categories, not workflows.** The 11 views are named after data
+domains (Telemetry, Transcripts, Actions, Callability, Radio Panel) rather than organized around
+what the pilot is doing. During active flight a pilot would want voice status, radio context,
+callability, and transcript in one glance — instead they are spread across five separate tabs.
+
+### Quantified inventory
+
+| Surface | Count | Notes |
+|---------|-------|-------|
+| Tauri commands | 54 | ~12 are dev/test only |
+| Tauri event channels | 13 | 1 monolithic state + 12 domain events |
+| HTTP endpoints | 9 | External consumers (Rio, tooling) |
+| Contract schemas | 27 | Well-structured, no changes needed |
+| Frontend views | 11 | + 4 settings/overlay panels |
+| Zustand stores | 3 | worldStore, sessionStore, uiStore |
+
+## Pilot-Visible Outcomes
+
+When this roadmap item closes:
+
+- the desktop app has three clear modes — Setup, Flying, and Review — that match the pilot's
+  workflow rather than forcing navigation through data-category tabs
+- the Setup mode gets a pilot from "app launched" to "ready to fly" in a single screen that
+  combines readiness checks and essential settings, replacing the current three-view shuffle
+  between Launch Readiness, System Health, and Settings
+- the Flying mode shows voice status, radio context, callability, and transcript in one unified
+  cockpit view so the pilot never needs to switch tabs during active play
+- the Review mode provides a unified session timeline with merged event types and session
+  statistics for post-flight debrief
+- developer tools remain accessible but are gated behind a dev toggle rather than occupying
+  first-class sidebar slots
+- UI responsiveness improves because each view only receives the events it needs, not the full
+  state blob on every BIOS switch change
+
+## Technical Enablers
+
+### Domain-scoped backend events
+
+Replace the monolithic `world-model-changed` with focused event channels:
+
+| Event | Payload shape | Trigger | Replaces |
+|-------|---------------|---------|----------|
+| `connectivity-changed` | `SourceStatusMap` (dcsBios, vaicomState, vaicomEvents, dcsLua, rio) | On any source status transition | `status` slice of `world-model-changed` |
+| `comms-changed` | `{mission, player, radios, recipients}` | On VAICOM state update | `comms` slice of `world-model-changed` |
+| `flight-context-changed` | `{phase, phase_confidence, power_state, altitude_ft, ias_kts, aircraft_type}` | Coalesced ~2 Hz from derived state | `derived` + select `lua` fields of `world-model-changed` |
+| `audio-health` | (unchanged) | ~2 Hz | Already exists |
+
+The `flight-context-changed` payload carries engineering-truth values from the Lua Export
+API, not cockpit instrument indications from DCS-BIOS gauge denormalization. Fields like
+`altitude_ft` and `ias_kts` reflect simulation engine state. Instrument-indicated values
+(e.g., cockpit airspeed needle readings via `Indicated<T>`) are a separate data tier
+available through the gauge tooling described in
+[ADR-015](../adr/adr-015-gauge-denormalization-tuning.md), not through domain events.
+
+Each new event carries only its domain. Existing `world-model-changed` continues alongside new
+events during migration, then is deprecated once all consumers have moved.
+
+### Unified voice session envelope
+
+Merge voice-related channels into a single `voice-session` channel carrying a discriminated union:
+`ptt_session_begin`, `recognition_partial`, `recognition_final`, `ptt_session_end`,
+`fallback_engaged`, `ambiguous_recipient`. Separate tool execution outcomes into a dedicated
+`action-outcome` channel: `tool_dispatched`, `tool_blocked`, `tool_completed`.
+
+This replaces four separate subscriptions (`ux-event`, `ptt-session`, `recognition-partial`, and
+voice-related variants of `transcript-event`) with two semantically clear channels.
+
+### Matching hydration commands
+
+Each domain-scoped event should have a matching hydration command that returns the same shape:
+
+| Command | Returns | Purpose |
+|---------|---------|---------|
+| `get_connectivity` | Same as `connectivity-changed` payload | Initial load for health views |
+| `get_comms` | Same as `comms-changed` payload | Initial load for radio context |
+| `get_flight_context` | Same as `flight-context-changed` payload | Initial load for status bar |
+| `get_audio_health` | Same as `audio-health` payload | Already exists |
+| `get_ptt_state` | Same as `ptt-state-changed` payload | Already exists |
+
+### Store split
+
+Split `worldStore` into two stores that match the event separation:
+
+- `connectivityStore` — source health and process status (changes infrequently)
+- `flightStore` — comms, flight context, PTT, audio health (changes frequently during flight)
+
+`sessionStore` and `uiStore` remain, with `sessionStore` updated to consume the unified
+`voice-session` and `action-outcome` channels instead of four separate channels.
+
+The store split requires extracting the reconnection state machine (heartbeat watchdog,
+exponential backoff, revision gating, abort-controller-based retry) from the current
+monolithic `worldStore` into a dedicated `connectionStore` that gates all domain stores.
+An atomic hydration protocol must be defined so that reconnection hydrates all domain
+stores before setting the connected state. This design prerequisite should be resolved
+before the split implementation begins.
+
+### Command tier gating
+
+Separate Tauri commands into three tiers without changing their implementation:
+
+| Tier | Visibility | Examples |
+|------|-----------|----------|
+| Pilot | Always available | `get_connectivity`, `get_comms`, `start_audio_capture`, `set_ptt_binding` |
+| Agent | HTTP API only (bearer auth) | `/v1/command`, `/v1/capabilities`, `/v1/stream` |
+| Dev | Gated behind `KIKI_DEV` or app mode | `simulate_ptt`, `run_ptt_smoke`, `test_recognition_with_wav`, `log_frontend_error` |
+
+The frontend hides dev-tier UI when not in dev mode. Commands themselves remain registered; the
+gate is on the desktop view layer.
+
+### Three-mode desktop layout
+
+Replace the current 11-view sidebar with a mode switcher:
+
+**Setup mode** — a single screen combining readiness checklist (source connectivity, audio health,
+PTT bindings, VR status) with inline quick-settings (audio device, speaker, volume, PTT binding
+editor, VR profile). Replaces current LaunchReadinessView, SystemHealthView, and the
+settings-relevant portions of SettingsView.
+
+**Flying mode** — a single composite view with four zones: Voice HUD (PTT timer, partial
+transcript, last result), Radio Context (mission, player, radio list, recipients), Callability
+(filtered "what can I say" with cooldown timers), and Transcript (merged voice commands, action
+outcomes, and in-game radio in one scrolling timeline). Replaces current VoiceHudView,
+RadioPanelView, CallabilityView, TranscriptView, and ActionFeedbackView.
+
+**Review mode** — a unified session timeline merging all event types chronologically, with category
+filters and summary statistics. Replaces current SessionTimelineView and the historical view of
+ActionFeedbackView.
+
+**Dev panel** — toggled via a gear icon or `KIKI_DEV`, containing the raw state viewer, intent
+testing, dev PTT simulation, and process diagnostics. Absorbs current TelemetryView,
+IntentTestingTab, DashboardView, and dev PTT controls from TranscriptView.
+
+## Key Risks / Unknowns
+
+- **Event splitting granularity.** If domain events fire too frequently or too rarely, some views
+  may over-render or feel laggy. The coalescing strategy (especially for `flight-context-changed`
+  at ~2 Hz) needs validation under real DCS load.
+- **Migration window.** Running old and new event paths in parallel increases backend work during
+  the transition. The duration of the overlap period should be bounded.
+- **Flying mode layout density.** Combining five views into one composite screen risks information
+  overload. The layout needs pilot-driven feedback to validate zone sizing and information
+  hierarchy.
+- **Review mode data volume.** Merging live ring-buffer events with persisted JSONL session events
+  into one timeline may surface deduplication or ordering issues at scale.
+- **Store split overhead.** Moving from one `worldStore` to two stores (`connectivityStore` +
+  `flightStore`) adds subscription coordination. The benefit must outweigh the complexity for the
+  component set we actually have.
+- **Plugin namespace evolution.** Domain event payloads are designed aware of the plugin
+  architecture's `plugins.dcs.*` namespace (see
+  [plugin-architecture-rfc.md § 11](../arch/plugin-architecture-rfc.md#11-unifiedstate-schema-evolution)).
+  Event payload field naming should use structures compatible with the future namespace
+  so that reconciliation at Plugin Phase 1 is a mapping exercise, not a redesign.
+  Implementation proceeds independently without plugin dependencies.
+
+## Dependencies
+
+- [../arch/ui-observability.md](../arch/ui-observability.md) — current UI signal model
+- [../../desktop/README.md](../../desktop/README.md) — current desktop frontend docs
+- [../../contracts/unified-state.schema.json](../../contracts/unified-state.schema.json) — world
+  model schema
+- [../../contracts/ui-event-ux.schema.json](../../contracts/ui-event-ux.schema.json) — UX event
+  schema
+- [../../contracts/ui-event-ptt-session.schema.json](../../contracts/ui-event-ptt-session.schema.json) — PTT session schema
+- [../../contracts/ui-event-recognition-partial.schema.json](../../contracts/ui-event-recognition-partial.schema.json) — recognition partial schema
+- [../../contracts/stream-frame.schema.json](../../contracts/stream-frame.schema.json) — streaming
+  frame schema
+- [../../contracts/overlay-payload.schema.json](../../contracts/overlay-payload.schema.json) —
+  overlay payload schema
+- [vr-native-operator-experience.md](vr-native-operator-experience.md) — the first-run onboarding
+  work overlaps with the Setup mode proposal here
+- [README.md](README.md) — delivery sequencing and wave ordering for this item relative
+  to other roadmap items
+
+## Exit Criteria
+
+- domain-scoped events (`connectivity-changed`, `comms-changed`, `flight-context-changed`) are
+  emitted from the backend and consumed by the frontend stores
+- the monolithic `world-model-changed` event is no longer the primary state transport for the
+  desktop UI
+- voice interaction events flow through a unified `voice-session` channel with a discriminated
+  union payload
+- tool execution outcomes flow through a dedicated `action-outcome` channel
+- the desktop frontend has a mode switcher (Setup, Flying, Review) instead of an 11-item sidebar
+- Setup mode combines readiness checks and essential settings in a single flow
+- Flying mode shows voice HUD, radio context, callability, and transcript without tab switching
+- dev-only views and commands are gated behind dev mode and do not appear in the default navigation
+- hydration commands match the shape of their corresponding event payloads
+- `ui-observability.md` and `desktop/README.md` are updated to reflect the new layout and event
+  model
+
+## Non-Goals
+
+- changing the HTTP/SSE API surface (`/v1/state`, `/v1/stream`, etc.) — that surface serves
+  external consumers and is already well-structured
+- changing the VR overlay shared-memory pipeline or overlay payload schema
+- redesigning the contract schema layer — the current schemas are sound
+- adding new telemetry fields or expanding DCS data coverage
+- implementing the first-run onboarding wizard (tracked separately under the VR-native operator
+  experience roadmap item)
+- changing the WebSocket IPC between Core and Rio
+
+## Phased Delivery
+
+This work can be delivered incrementally without breaking the existing UI at any step.
+
+**Phase 1 — Domain-scoped events.** Add new events alongside the existing `world-model-changed`.
+Migrate stores one at a time. No frontend layout changes. The old event continues to fire in
+parallel.
+
+**Phase 2 — Unified voice session envelope.** Introduce the `voice-session` and `action-outcome`
+channels. Update `sessionStore` to consume them. Deprecate the four fragmented channels.
+
+**Phase 3 — Mode-based layout.** Implement the three-mode navigation and composite views. Start
+with Flying mode (highest pilot impact), then Setup, then Review. Dev panel gating can land in
+any phase.
+
+**Phase 4 — Deprecation cleanup.** Remove `world-model-changed` as the primary desktop transport.
+Remove deprecated event channels. Remove unused pull commands. Update owning docs.
+
+## Closeout Rule
+
+When complete, move the durable results into
+[../arch/ui-observability.md](../arch/ui-observability.md) (updated signal and event model),
+[../../desktop/README.md](../../desktop/README.md) (updated view layout and store architecture),
+and module docs under `crates/kiki-desktop/src/` (updated command and event wiring). Then reduce
+this file to reflect any remaining follow-up or delete it entirely.
