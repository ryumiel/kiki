# Roadmap

Milestone-level direction for Kiki. This document tracks completed phases, active milestones, and major follow-up work. It is not a day-to-day task log; durable structural debt belongs in [docs/tech-debt/](../tech-debt/README.md).

## Completed

Phases 21–25 were implemented via VAICOM PRO integration (3.0.8.1+). See the archive for the
original phase planning and design rationale.

<details>
<summary>Original phase summary and architecture decisions</summary>

| Phase | Name | Doc |
|-------|------|-----|
| 21 | DCS Lua Integration | [archive](../archive/phase-21-dcs-lua-integration.md) |
| 22 | Comm Menu Automation | [archive](../archive/phase-22-comm-automation.md) |
| 23 | Jester Integration | [archive](../archive/phase-23-jester-integration.md) |
| 24 | Mission Context | [archive](../archive/phase-24-mission-context.md) |
| 25 | Message Interception | [archive](../archive/phase-25-message-interception.md) |

**Key technical decisions from this era:**

| Decision | Choice | Rationale |
|----------|--------|-----------|
| IPC Transport | VAICOM PRO (3.0.8.1+) | Replaces custom TCP hooks for better compatibility and stability |
| Message Format | JSON | Consistent with existing core ↔ agent protocol |
| Lua Location | N/A | No longer requires custom Lua hooks (legacy hooks removed; VAICOM PRO is primary) |
| Jester Control | VAICOM AIRIO | Industry standard for Jester integration |

**Post-MVP architecture (current):**

```
┌─────────────┐       DCS-BIOS        ┌─────────────────┐
│  DCS World  │──────(UDP read-only)──►│                 │
│             │                        │   Rust Core     │
│  VAICOM PRO │◄─────(UDP/Filesystem)──►│                 │
│             │                        │                 │
└─────────────┘                        └────────┬────────┘
      │                                         │
      ▼                                         ▼
┌─────────────┐                        ┌─────────────────┐
│ Comm Menus  │                        │  Agent Service  │
│ Jester AI   │                        └─────────────────┘
│ Radio State │
└─────────────┘
```

Patterns derived from VAICOM Community source code (`third_party/VAICOM-Community/`):
- **LuaSocket** for network communication
- **GetDevice():performClickableAction()** for cockpit control
- **Recipient Discovery**: tankers (Navy One, Bloodhound, Mauler), AWACS, and Arleigh Burke-class destroyers via dynamic recipients
- **Message hooks** for AI response interception

</details>

---

<details>
<summary>Recently completed features</summary>

### Vosk Two-Stage Grammar Swap

Support for parameterized commands (e.g., crew "request refueling" followed by a fuel type) via
mid-session Vosk grammar swapping. The `RecognizerBackend` trait was extended with `swap_grammar`
and `partial_result`. The orchestrator gained a three-stage state machine
(`Command → AwaitingSwap → Parameter`) with a 500 ms partial-result stabilisation window before
committing the grammar swap. Parameterized intents declare a `parameter_grammar` phrase list in
their `intent_definitions/*.json` file; `GrammarManager` pre-serialises these for O(1) lookup.

See [`crates/kiki-speech/vosk-intent-recognizer.md`](../../crates/kiki-speech/vosk-intent-recognizer.md#two-stage-grammar-swap)
for the full design.

### VR Preview: SHM Consumer + Protocol v2 + OpenXR Field Fix

Converted VR Compositor Preview from standalone compositor to shared-memory consumer (mirroring
the OpenXR layer). Added `cylinder_radius_m` to `LayoutDescriptor` (protocol v2), fixed the OpenXR
layer's field-mapping bug, and made the Preview show the same data as the in-headset view.

Key commits: `243dcb6` (protocol v2), `3768ac4` (OpenXR fix), `bdf5994` (SHM consumer), `aed6120` (docs)

### Live VR Overlay Preview on Settings Change

Real-time VR overlay preview when editing settings in the launcher. VrBridge is the sole SHM
producer; `VrCommand` enum transports both `OverlayPayload` and `VrSettings` over the same channel.
Mock widget fixtures render a preview when DCS is offline.

Key commits: `713a665` (VrCommand), `88dd277` (update_settings), `92e5972` (mock data), `c5c8078` (Live Preview toggle)

### PTT Audio Bridge Deadlock Fix

Three bugs discovered during live DCS testing, all fixed:

1. **WS mutex deadlock** — replaced shared-mutex WS writes with persistent writer actor fed by
   `mpsc` channels. Commit: `080f798`
2. **Latency clips first syllables** — reordered Pressed handler to start audio capture before
   acquiring locks. Commit: `592f49b`
3. **Stale queued events** — added stale event coalescing via `try_recv()` drain loop with
   last-wins strategy. Commit: `592f49b`

</details>

---

## Active Milestones

### UX Overhaul (Phases 0–5)

VR-first UX improvement across desktop launcher and VR overlay. Architecture and tech debt
prioritized over features. See [`ux-overhaul.md`](ux-overhaul.md) for the full roadmap.

Source analyses: [`ux-improvement-report.md`](ux-improvement-report.md),
[`ux-improvement-report-addendum.md`](ux-improvement-report-addendum.md)

**Phase summary:**
- **Phase 0 — Correctness Fixes** *(complete)*: Fixed dashboard status bug, hid broken style overrides UI, removed dead Preview Config button, added channel drop logging, added three-state status pills (waiting/ok/error)
- **Phase 1A — Data Flow Core** *(complete)*: Poll→push (4 new event channels), zustand state stores
- **Phase 1B — Persistence & UX Polish** *(complete)*: Backend session event log (stub), save standardization, error toasts, connection retry
- **Phase 2 — VR Overlay Polish** *(complete)*: Wire style overrides, flight-phase DND, widget animations, overlay profiles, urgency-based opacity, overlay health check
- **Phase 3 — VR Overlay Expansion** *(complete)*: Audio earcons (3 opus assets), VR accessibility (shape coding + angular font sizing), FOV zone visualizer (16:9 viewport), WidgetRenderer trait (open-closed extensibility)
- **Phase 4 — Desktop Reorganization** *(complete)*: Sidebar grouping, launch readiness home screen, unified session timeline, callability panel
- **Phase 5 — Long-Term Architecture** *(5.1 complete)*: Headless core mode ([ADR-005](../adr/adr-005-headless-core-mode.md)), multi-consumer SHM, onboarding wizard

---

## Recently Completed

### Phase 5.1: Headless Core Mode — Complete

Extracted runtime services from the desktop app into `kiki-runtime` crate with feature-gated
hardware dependencies. Created `kiki-headless` binary for full flight assistant without
desktop UI. Key deliverables: `RuntimeEventBus` trait, `VrSettingsCompat` cross-platform type,
`NullAudioCapture`/`NullAudioMixer` null implementations, thin Tauri command wrappers.

See [ADR-005](../adr/adr-005-headless-core-mode.md) and
[ux-overhaul.md Phase 5.1](ux-overhaul.md#51-headless-core-mode-complete).

### Audio Pipeline Hardening — Complete

Four-phase hardening of the intent recognition and audio pipeline based on a consolidated
architect + critic review. Fixed two confirmed production bugs (BridgeClient chunk receiver
abort panic, silent audio capture failure), extracted `AudioSource` trait for deterministic
integration testing, added automated PTT event loop test coverage (13 test cases), and applied
housekeeping (orchestrator test extraction, single-threaded runtime invariant documentation,
prefix resolver extraction, VAD config parameterisation).

### UI Pipeline (Phases 1–4) — Complete

Full observability and testability pipeline from Rust backend through React frontend to VR overlays.

See [`ui-pipeline/implementation-plan.md`](ui-pipeline/implementation-plan.md) for the
full plan, with reference documents:
- [`ui-pipeline/arch-review.md`](ui-pipeline/arch-review.md) — architecture assessment
- [`ui-pipeline/signal-catalog.md`](ui-pipeline/signal-catalog.md) — signal inventory and transport rules

**Phase summary:**
- **Phase 1 — Foundations**: `RuntimeWiring` extraction, dead overlay removal, session correlation (`trace_id` end-to-end)
- **Phase 2 — UX Signals**: Event `kind` discriminator, PTT lifecycle emits, per-action UX events, recognition partials, transcript extensibility
- **Phase 3 — Frontend & Testability**: Typed SDK (33 commands migrated), 4 pilot-facing Views (Voice HUD, Radio Panel, Action Feedback, System Health), VR trait-gate (cross-platform `AtlasRenderer`/`OverlayPublisher` traits)
- **Phase 4 — Health & Polish**: `AudioHealthSnapshot` observability, Channel Rules ADR, VR recognition/dispatch overlays (`overlay_tx` in PTT event loop), OpenXR `quad_math` C++ extraction (6 tests), VR pipeline integration validation (15 tests, `CapturingPublisher`)

---

## Planned Milestones

### Flight Phase Filtering

Defined in [ADR-007](../adr/adr-007-intent-routing-radio-gating.md):

Phase-based intent gating (e.g., cannot request takeoff while airborne). The foundation is already
in place: `world_model.snapshot.phase` and `weight_on_wheels` are available. The `PHASE_MISMATCH`
error code is reserved in the ToolBridge validation chain. Requires adding phase rules per intent
category.

### Custom DCS Lua Telemetry Gaps (Remaining)

Noted in [`docs/arch/vaicom-comms-model.md`](../arch/vaicom-comms-model.md):

`JarvisExport.lua` now covers engine actuals, fuel, extended kinematics, identity, and armament
(Group A complete). Remaining gaps: TACAN channel, some gauge readings not available via DCS-BIOS
or LoGetSelfData. [ADR-008](../adr/adr-008-dcs-source-selection.md) and its supporting appendix catalog the fields and their recommended
primary/fallback sources. Next: Group B (slow systems: electrical, hydraulics, caution lights).

### Recipient Unit-Type Discrimination

Noted in [ADR-007](../adr/adr-007-intent-routing-radio-gating.md):

The `is_category_compatible()` function currently accepts both `Atc` and `Carrier` intents against
`"ATC"` reccat. A `recipient.unit_type` check would prevent carrier intents against shore ATC more
precisely. Currently safe but imprecise; a hook point is already marked in
`src/core/tool_bridge.rs`.

---

## Related Tech Debt

- [VR SHM multi-consumer gap](../tech-debt/vr-shm-multi-consumer.md) — the current shared-memory transport only supports one reliable consumer at a time.

---

## Future Ideas

These have been mentioned in design docs or planning sessions but are not yet designed or scheduled:

- **Multi-aircraft support** — Generic field namespace in Core (`kinematics.mach`,
  `engine.left.rpm_actual`) with per-airframe mapping tables in adapters. Concept documented in
  [ADR-008](../adr/adr-008-dcs-source-selection.md#multi-aircraft-architecture-concept).
  Currently F-14 Tomcat only.
- **Multiplayer safety** — DCS Lua export has MP permission gates; some fields are OWNSHIP-only.
  The investigation doc classifies all fields by MP safety; a full multiplayer mode would need
  awareness of which data is available per context.
- **AI personality / TTS** — xAI Realtime API supports TTS audio generation. Voice sample
  generation script (`scripts/generate-voice-samples.mjs`) exists but TTS in the main pipeline
  is not yet wired. LiveKit voice agent design (`docs/design/livekit-voice-agent.md`) has a TTS
  checkbox marked as future.
- **Map-aware ATC filtering** — Restrict ATC grammar to the currently active/nearest airfield
  based on DCS telemetry. Mentioned in
  [`crates/kiki-speech/vosk-intent-recognizer.md`](../../crates/kiki-speech/vosk-intent-recognizer.md#future-work).
- **Configurable theme presets** — VR overlay `theme_preset` field exists in `VrSettings` but
  only a default preset is supported end-to-end. Style overrides are the prerequisite.
