# UX Improvement Report: Desktop Launcher & VR Overlay

> **Date:** 2026-03-04
> **Status:** Draft — for review and prioritization
> **Scope:** Desktop UI (`desktop/src/`), VR overlay (`kiki-vr-compositor/`, `kiki-vr/`)

## Table of Contents

- [Current State Summary](#current-state-summary)
- [Core Problem](#core-problem)
- [Recommendations](#recommendations)
  - [1. Desktop UI: Reorganize Around User Workflow](#1-desktop-ui-reorganize-around-user-workflow)
  - [2. VR Overlay: Profiles Instead of Raw Settings](#2-vr-overlay-profiles-instead-of-raw-settings)
  - [3. VR Overlay: Fix the Immersion Gaps](#3-vr-overlay-fix-the-immersion-gaps)
  - [4. Desktop UI: Launch Readiness Dashboard](#4-desktop-ui-launch-readiness-dashboard)
  - [5. Monitor & Debug: Unified Timeline](#5-monitor--debug-unified-timeline)
  - [6. Technical Debt Affecting UX](#6-technical-debt-affecting-ux)
- [Priority Order](#priority-order)
- [Appendix: Current Architecture Snapshot](#appendix-current-architecture-snapshot)

---

## Current State Summary

### Desktop App

- **9 flat sidebar tabs**, no grouping, no routing.
- `App.tsx` is a god component (~400 lines, ~20 state vars, all prop-drilled).
- Three different save patterns across Settings (auto-save on Enter, manual "Save Audio Settings", separate "Save Settings" for VR).
- Aggressive polling (50ms audio level, 200ms PTT/audio status, 2s core health, 5s system health) with no adaptive backoff.
- Strong domain features (PTT binding, intent testing, VR zone config) but navigation doesn't guide the user through a natural workflow.
- No keyboard shortcuts, no deep linking, no command palette.
- Error handling goes to `console.error` — no user-visible toasts or notifications.

### VR Overlay

- Sophisticated backend: cylindrical projection, 3x3 zone grid, triple-buffered shared memory, Direct2D/DirectWrite atlas rendering.
- Style overrides are collected by the UI but **never applied** by `VrBridge` — the settings promise something the backend doesn't deliver.
- `StyleOverridesConfig` schema in the frontend (hex color strings) does not match the backend `StyleOverrides` (RGBA float arrays).
- No actual OpenVR/SteamVR consumer exists yet — only a desktop preview tool.
- Hard widget dismiss (no fade animation), no DND mode, no flight-phase gating.
- Channel backpressure drops messages silently (bounded mpsc, capacity 64).

---

## Core Problem

The UI is organized by **technical concern** (Audio, Telemetry, VR Settings, Intents) rather than by **user task**. A pilot's actual workflow is:

1. **Before flight** — "Is everything working?"
2. **Configure** — "Tune my preferences"
3. **During flight** — "Monitor what's happening" (mostly via VR overlay)
4. **After flight / debugging** — "What went wrong?"

The current flat sidebar doesn't map to this. A pilot sees 9 unlabeled tabs and has to learn which tab answers which question.

---

## Recommendations

### 1. Desktop UI: Reorganize Around User Workflow

Replace the flat 9-tab sidebar with **3 grouped sections** that mirror the pilot workflow:

```
── PRE-FLIGHT ──────────────
   System Health        (current SystemHealthView — the "green light" check)
   Dashboard            (current DashboardView — services & connection status)

── SETTINGS ────────────────
   Audio & PTT          (merge AudioPttTab — devices, volumes, PTT bindings)
   VR Overlay           (current VrOverlaySettings — zones, themes, preview)
   General              (current SettingsTab general — API keys, paths, network)

── MONITOR & DEBUG ─────────
   Voice HUD            (current VoiceHudView — live PTT, partials, recognition)
   Comms Log            (current TranscriptView — message history)
   Radio Panel          (current RadioPanelView — frequencies, contacts)
   Action Feed          (current ActionFeedbackView — tool dispatch trace)
   Intent Testing       (current IntentTestingTab — developer/debug tool)
```

**Rationale:**
- Pre-flight is what you check before putting on the headset.
- Settings is what you configure once and rarely touch.
- Monitor & Debug is what you use during or after a session.
- This mirrors the documented pilot workflow: View D (health) → configure → Views A/B/C (monitor) → debug.

**Additional navigation improvements:**

| Feature | Rationale |
|---------|-----------|
| Keyboard shortcuts (Ctrl+1–9) for tab switching | Flight sim users are keyboard-heavy; mouse-only nav is slow |
| Ctrl+K command palette | Quick access to actions (start capture, launch preview, toggle DND) without navigating tabs |
| Persistent status strip at top of every view | 3 pill badges (DCS / Audio / Agent) so the pilot never switches tabs just to check connectivity |

---

### 2. VR Overlay: Profiles Instead of Raw Settings

The current VR config screen exposes every knob (zone anchors, cylinder radius, safe zone degrees, slice counts, per-widget dismiss timers). This is powerful but overwhelming for a pilot who just wants "subtitles that don't block my HUD."

**Proposal: Two-tier configuration**

#### Tier 1 — Overlay Profiles (for most users)

```
┌─────────────────────────────────────────┐
│  Choose a Profile                       │
│                                         │
│  [●] Minimal     Subtitles only,        │
│                   bottom-center,         │
│                   auto-dismiss 3s        │
│                                         │
│  [ ] Standard    Subtitles + comms,     │
│                   bottom-center + left,  │
│                   default timers         │
│                                         │
│  [ ] Full HUD    All widgets enabled,    │
│                   optimized for          │
│                   carrier ops            │
│                                         │
│  [ ] Custom      Your saved settings    │
│                                         │
│  Theme: [Dark ▾] [Cockpit] [Hi-Con]    │
│                                         │
│  Opacity: ████████░░░░ 75%              │
│                                         │
│  [Preview in Window]  [Save]            │
└─────────────────────────────────────────┘
```

**Profile definitions:**

| Profile | Widgets Enabled | Zones | Dismiss | Use Case |
|---------|----------------|-------|---------|----------|
| Minimal | Subtitle only | BottomCenter | 3s | Free flight, sightseeing |
| Standard | Subtitle + CommsCard | BottomCenter + BottomLeft | 5s / 8s | General missions |
| Full HUD | All (Subtitle + CommsCard + Checklist) | BottomCenter + BottomLeft + MiddleRight | 5s / 8s / sticky | Carrier ops, complex missions |
| Custom | User-defined | User-defined | User-defined | Power users |

#### Tier 2 — Advanced (current settings, behind "Customize" expander)

The zone grid, per-widget anchors, dismiss timers, cylinder geometry — all still accessible but hidden behind an "Advanced" expander. Power users get everything; casual users get profiles.

**Key additions:**

- **Per-mission profile switching** — different missions need different overlay density (carrier trap vs. free flight). Could eventually auto-switch based on mission type.
- **Profile export/import** — share configurations between installs or with other pilots.

---

### 3. VR Overlay: Fix the Immersion Gaps

Issues that break immersion or frustrate a pilot in VR:

| Issue | Impact | Proposed Fix |
|-------|--------|-------------|
| Style overrides never applied | Pilot changes font size/color in settings, nothing happens in the overlay | Wire `VrSettings.style_overrides` through `VrBridge::with_settings()` → `StyleConfig::with_overrides()` |
| StyleOverridesConfig schema mismatch | Frontend sends hex strings, backend expects `[f32; 4]` RGBA — silent mismatch | Add conversion layer in VrBridge or align schemas |
| Hard dismiss (no fade) | Widget pops in/out jarringly — breaks the "painted on glass" feel | Add opacity ramp over last 500ms of dismiss timer |
| No "Do Not Disturb" mode | Overlay fires during carrier trap or dogfight | Add flight-phase gating: suppress non-warning overlays when `flight_phase ∈ {APPROACH, LANDING, COMBAT}` |
| Long text truncates silently | Pilot sees half a message, no indication of truncation | Add ellipsis indicator; optionally wrap text within `subtitle_max_width` |
| Channel drops lost silently | Under rapid fire, 64-capacity mpsc overflows with no logging at call site | Log drops via `tracing::warn!`, surface count in System Health |
| Center zone only warns | Pilot can place subtitle over gunsight | Add opt-in "block center zone" toggle (hard-prevent, not just warn) |
| No VR headset consumer | Entire SHM pipeline has no OpenVR/SteamVR endpoint | Requires separate design — document as prerequisite |

**Urgency-based opacity model:**

Instead of uniform opacity for all widgets, vary by severity:

| Severity | Opacity | Examples |
|----------|---------|----------|
| Warning/Error | 100% | "RADIO 2 OFF", system errors |
| Confirmation | 70% | "Seat Reset Executed", intent confirmed |
| Info | 50% | Partial transcript, status updates |
| Ambient | 30% | Checklist (after initial display) |

The pilot's eye naturally goes to the brightest element, preserving immersion for routine overlays while ensuring warnings demand attention.

---

### 4. Desktop UI: Launch Readiness Dashboard

System Health (View D) is the last thing a pilot sees before putting on the headset. It should inspire confidence, not require interpretation.

**Current:** A list of green/red checkmarks — functional but clinical.

**Proposed: "Launch Readiness" dashboard**

```
┌──────────────────────────────────────────────┐
│           LAUNCH READINESS                    │
│                                              │
│   DCS Connection    ██████████  CONNECTED    │
│   Audio Capture     ██████████  ACTIVE       │
│   PTT Bindings      ██████████  4/4 BOUND    │
│   Vosk Model        ██████████  LOADED       │
│   VR Overlay        ██████████  PREVIEW OK   │
│   Agent Service     ░░░░░░░░░░  OPTIONAL     │
│                                              │
│   ┌──────────────────────────────────────┐   │
│   │  ALL SYSTEMS GO                      │   │
│   │  Ready to fly. Have a good sortie.   │   │
│   └──────────────────────────────────────┘   │
│                                              │
│   Audio Level: ████████░░░░ (good)           │
│   Last Recognition Test: "request startup"   │
│   VR Profile: Standard / Dark Theme          │
│                                              │
│   [Test Mic]  [Test VR Preview]  [Minimize]  │
└──────────────────────────────────────────────┘
```

**Key additions over current SystemHealthView:**

| Feature | Rationale |
|---------|-----------|
| Audio level preview inline | Don't make the pilot navigate to Settings just to check mic level |
| One-click mic test | Speak, see recognition result inline — quick confidence check |
| Active VR profile display | Confirm which overlay config will be active in VR |
| "Minimize to tray" button | Pilot confirms green, minimizes, puts on headset — clear transition point |
| Progress bar style (not just checkmarks) | More scannable at a glance; color gradient from red→yellow→green |

---

### 5. Monitor & Debug: Unified Timeline

When a pilot takes off the headset to debug, they need answers fast. Currently related data is spread across 3 tabs:

- **Comms Log** (TranscriptView) — message history
- **Action Feed** (ActionFeedbackView) — tool dispatch/complete/blocked events
- **Voice HUD** (VoiceHudView) — recognition history, fallbacks, ambiguity

These are the same workflow viewed from different angles. A pilot saying "What happened when I requested approach?" has to check all three.

**Proposal: Unified Session Timeline**

A single chronological view that merges all event types, with filter chips:

```
┌──────────────────────────────────────────────┐
│  SESSION TIMELINE                             │
│  [All] [Voice] [Comms] [Actions] [System]    │
│  Search: [________________________] [Export]  │
│                                              │
│  14:32:05  PTT TX1 pressed (ATC)       VOICE │
│  14:32:05  Partial: "batumi tow..."    VOICE │
│  14:32:07  Final: "request startup"    VOICE │
│  14:32:07  → Intent: atc_request_start COMMS │
│  14:32:07  Tool dispatched (trace:a3f) ACTION│
│  14:32:08  Tool completed (1.2s)       ACTION│
│  14:32:08  Overlay: "Startup Approved" SYSTEM│
│                                              │
│  14:33:12  PTT TX2 pressed (Flight)    VOICE │
│  14:33:14  Ambiguous recipient:        VOICE │
│            Candidates: Uzi-21, Uzi-22        │
│  14:33:14  Fallback → Agent Service    VOICE │
│                                              │
│  [Load More]               Showing 50 of 247 │
└──────────────────────────────────────────────┘
```

**Supporting features:**

| Feature | Rationale |
|---------|-----------|
| Filter chips (Voice / Comms / Actions / System) | Focus on one concern without switching tabs |
| Text search | Find specific intents, recipients, or error messages |
| Export (JSON/CSV) | Post-flight analysis, bug reports, sharing with community |
| Trace ID linking | Click a trace ID to see the full PTT→recognition→dispatch→overlay chain |
| Persistent storage | Current 100-message ring buffer is volatile — persist to IndexedDB or file |

**Additional debug view: Callability Panel**

The backend exposes `list_capabilities` (returns `CallabilityEntry[]` with `callable`, `blocked_reason`, `cooldown_remaining_ms`) but no UI consumes it. This should surface as a "What Can I Say?" panel:

```
┌──────────────────────────────────────────┐
│  AVAILABLE COMMANDS (ATC context)        │
│                                          │
│  ● request_startup         Ready         │
│  ● request_taxi            Ready         │
│  ○ request_takeoff         Blocked:      │
│                            Not on runway │
│  ● request_departure       Ready         │
│  ◌ abort_takeoff           Cooldown: 3s  │
└──────────────────────────────────────────┘
```

This is the single most useful debugging tool for a pilot who says something and nothing happens.

---

### 6. Technical Debt Affecting UX

These aren't user-visible features but directly impact the quality and reliability of the experience:

| Debt | User Impact | Priority | Effort |
|------|-------------|----------|--------|
| App.tsx god component (~20 state vars, all polling, all prop-drilling) | Sluggish tab switches, potential re-render cascades, hard to add features | High | Large — extract to React context providers or zustand stores |
| Inline styles pervasive (TranscriptView, AudioPttTab, SettingsTab, VrOverlaySettings) | Inconsistent spacing/colors/hover states across views; no `:hover`/`:focus` pseudo-classes | Medium | Medium — migrate to CSS modules or utility classes |
| 3 different save patterns | Confusing: auto-save on Enter (general), manual button (audio), separate button (VR) | Medium | Small — standardize on auto-save with debounce + toast confirmation |
| No error toast system | Errors go to `console.error`; user sees nothing when actions fail | High | Small — use existing `Overlay` component or add a toast provider |
| Deprecated "Preview Config" button still visible | Calls a no-op backend (`launch_preview_config` returns `Ok(())`) | Low | Trivial — remove from VrOverlaySettings.tsx |
| No connection retry UI | "ERR" pill with no "Reconnecting..." or "Retry" action | Medium | Small — add retry with exponential backoff + UI state |
| DashboardView Core Service row is dead logic | Switch/case always returns "Running (in-process)" regardless of actual state | Low | Trivial — simplify to static text or remove switch |
| `devPttOverrides` prop threading (3 levels, partially unused) | Dead code paths, confusion for contributors | Low | Small — audit and clean up unused props |
| Volume migration guard (`rawIn > 1.0` heuristic) | Fragile — value of exactly 1.0 is ambiguous | Low | Small — one-time data migration instead of runtime heuristic |
| No adaptive polling backoff | Continuous CPU load (50ms audio, 200ms status) even when idle | Medium | Medium — poll faster during active PTT, slower when idle |

---

## Priority Order

Ranked by impact on the pilot experience:

| # | Item | Category | Effort | Impact |
|---|------|----------|--------|--------|
| 1 | VR Profiles (Tier 1/2 config) | VR | Medium | High — most impactful for daily use |
| 2 | Wire style overrides to VrBridge | VR | Small | High — settings UI promises something it doesn't deliver |
| 3 | Sidebar grouping with section headers | Desktop | Small | High — reduces navigation friction every session |
| 4 | Launch Readiness dashboard | Desktop | Medium | High — the last screen before VR should inspire confidence |
| 5 | Error toast system | Desktop | Small | High — silent failures erode trust |
| 6 | DND / flight-phase overlay gating | VR | Medium | High — critical for immersion during high-workload phases |
| 7 | Unified session timeline + search | Desktop | Large | Medium — debugging should be fast, not a 3-tab scavenger hunt |
| 8 | Fade animations on widget dismiss | VR | Small | Medium — small but meaningful immersion improvement |
| 9 | Urgency-based opacity model | VR | Small | Medium — natural visual hierarchy for overlay widgets |
| 10 | Callability view ("What Can I Say?") | Desktop | Medium | Medium — most common pilot question answered in real-time |
| 11 | Keyboard shortcuts + command palette | Desktop | Medium | Medium — power user efficiency |
| 12 | Export session logs | Desktop | Small | Low — post-flight analysis and bug reporting |
| 13 | App.tsx state extraction | Tech Debt | Large | Medium — unblocks future feature development |
| 14 | Profile export/import | VR | Small | Low — sharing and backup |

---

## Appendix: Current Architecture Snapshot

### Component Tree (as of 2026-03-04)

```
<App>                                            desktop/src/App.tsx
  <MainLayout>                                   components/layout/MainLayout.tsx
    header = <GlobalHeader />                    components/layout/GlobalHeader.tsx
    sidebar = <Sidebar />                        components/layout/Sidebar.tsx
    footer = <GlobalStatusBar />                 components/layout/GlobalStatusBar.tsx
    children = {active tab view}
      "dashboard"       -> <DashboardView />     components/views/DashboardView.tsx
      "settings"        -> <SettingsView />       components/views/SettingsView.tsx
        <SettingsTab />                           components/settings/SettingsTab.tsx
          sub-tabs: "general" | "vr"
        <AudioPttTab />                           components/audio/AudioPttTab.tsx
      "comms"           -> <TranscriptView />     components/views/TranscriptView.tsx
      "telemetry"       -> <TelemetryView />      components/views/TelemetryView.tsx
      "voice-hud"       -> <VoiceHudView />       components/views/VoiceHudView.tsx
      "radio-panel"     -> <RadioPanelView />     components/views/RadioPanelView.tsx
      "action-feedback" -> <ActionFeedbackView /> components/views/ActionFeedbackView.tsx
      "system-health"   -> <SystemHealthView />   components/views/SystemHealthView.tsx
      "intents"         -> <IntentTestingTab />   components/intents/IntentTestingTab.tsx
    <Overlay />                                   components/overlay/Overlay.tsx
    <StateViewerModal />                          components/StateViewerModal.tsx
```

### VR Pipeline

```
Core OverlayPayload (broadcast channel)
  → VrOverlayHandle (Send+Sync, dedicated thread, mpsc capacity 64)
    → VrOverlay → VrBridge
      → payload_to_widget() conversion
      → Zone-based FIFO stacking (3 zones)
      → Atlas rendering (Direct2D/DirectWrite, 2048x2048 RGBA)
      → Zone layout → LayoutDescriptor
      → Triple-buffered SPSC shared memory (Local\KikiVROverlay)
        → Consumer (preview tool or future OpenVR renderer)
```

### Key Metrics

| Metric | Value |
|--------|-------|
| React components | 20 (14 views/panels + 4 overlay + 2 layout) |
| Sidebar tabs | 9 |
| Tauri commands (backend) | 39 |
| Frontend API functions | 33 |
| Tauri event channels | 7 |
| Custom hooks | 3 (+useDebounce) |
| State variables in App.tsx | ~20 |
| Polling intervals | 5 (50ms, 200ms, 2s, 2s, 5s) |
| Unused overlay components | 4 (Subtitle, CommCard, Checklist, Warning) |
| Deprecated UI elements | 1 ("Preview Config" button) |

### Related Documents

- [../../desktop/README.md](../../desktop/README.md) — current desktop frontend entry point and module boundary
- [VR Widget Zone Layout](../../crates/kiki-vr/vr-widget-zone-layout.md) — zone grid design, theme mockups
- [UI Pipeline Implementation Plan](../roadmap/ui-pipeline/implementation-plan.md) — Phases 1-4 (all complete)
- [Signal Catalog](../roadmap/ui-pipeline/signal-catalog.md) — 4 pilot-facing views (A/B/C/D)
- [Audio Mixer](../../crates/kiki-runtime/audio-mixer.md) — lane volume architecture
