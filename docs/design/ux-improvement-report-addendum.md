# UX Improvement Report — Addendum: Multi-Perspective Review

> **Date:** 2026-03-04
> **Status:** Draft — companion to [ux-improvement-report.md](ux-improvement-report.md)
> **Reviewers:** UX Designer perspective, Software Architect perspective

This addendum captures critiques of the original report from two independent perspectives,
each given freedom to think beyond the current architecture.

---

## Table of Contents

- [UX Designer Perspective](#ux-designer-perspective)
  - [Agreements](#ux-agreements)
  - [Disagreements](#ux-disagreements)
  - [Missing from Original Report](#ux-missing)
  - [Rethinks](#ux-rethinks)
- [Architecture Perspective](#architecture-perspective)
  - [Agreements](#arch-agreements)
  - [Disagreements](#arch-disagreements)
  - [Missing from Original Report](#arch-missing)
  - [Rethinks](#arch-rethinks)
- [Revised Priority Matrix](#revised-priority-matrix)
- [Key Corrections to Original Report](#key-corrections-to-original-report)

---

## UX Designer Perspective

### UX Agreements

**1. Workflow-based navigation (Rec #1) — Correct direction, but go further.**
The flat 9-button sidebar is disorienting. The PRE-FLIGHT / SETTINGS / MONITOR grouping maps to
how a pilot thinks. But just adding CSS section headers is insufficient — the sidebar should be
context-aware, collapsing irrelevant sections based on flight state.

**2. VR profiles as the primary interaction model (Rec #2) — Exactly right.**
A pilot who wants subtitles at the bottom of their HUD should not configure cylinder geometry.
The two-tier model (profiles + advanced expander) is the correct shape.

**3. Broken style overrides — Trust-destroying bug.**
The code comments it directly: `/* NOTE: Style overrides are persisted but not yet applied at runtime. */`
A setting that promises something and delivers nothing is worse than not having the setting at all.
The "Advanced Styling" expander should be hidden entirely until the backend wires it up.

**4. Unified Session Timeline (Rec #5) — Correct.**
Three views of the same event sequence, requiring the pilot to cross-reference. The unified timeline
is the right answer.

**5. Callability Panel — Most underrated recommendation.**
When speech recognition matches but nothing happens, the pilot is left in the dark. "What can I say?"
is the most common question in voice-controlled systems.

### UX Disagreements

**1. Fade animation timing — 500ms is wrong for VR.**
The report recommends a 500ms opacity fade for widget dismiss. In VR, a slow fade draws the
pilot's eye to the departing widget exactly when it should be leaving attention.

The correct VR dismiss behavior is **immediate dismiss with a brief "acknowledged" flash**
(50-100ms brighten then cut). The fade approach works for desktop notifications but fights against
the "painted on glass" metaphor — glass doesn't slowly fade, it's there or it's not.
What should animate is the **appearance** (fade in over 200ms), not the disappearance.

**2. DashboardView "always OK" bug is not Low priority.**
The report marks the `renderCoreServiceRow()` switch statement (returns "Running (in-process)" in
every branch, including `Failed`) as Low priority tech debt. From a user perspective, this means
the pilot could have a crashed core service and the dashboard would still say "Running — OK."
This is a **P0 correctness defect**, not Low-priority tech debt.

### UX Missing

**1. No First-Run Experience Exists.**
The app starts, shows "Loading Jarvis...", then drops onto the Dashboard with all status pills red
(DCS not running, no PTT bound, no audio configured). A page of errors with no guidance.
The report ignores onboarding entirely.

**Fix:** On first launch (detectable by absence of settings), show a guided 3-step wizard:
Microphone selection with live level meter → PTT binding (live capture) → VR profile selection.
After completing these steps, land on the Launch Readiness dashboard with meaningful green lights.

**2. Header Status Pills Train Pilots to Ignore Errors.**
Four status pills (Core, DCS, VAICOM, Agent). Three are red every time the pilot opens the app
before launching DCS. This trains pilots to ignore the status bar.

**Fix:** Status pills should only appear for conditions requiring action. If DCS isn't connected
because it's not running, show a neutral "Waiting for DCS" state. Reserve red for broken
connections, not absent connections.

**3. Cognitive Load During Flight — No "Quick Look" Affordance.**
If the pilot alt-tabs mid-flight, they see 9 tabs with no immediate answer to "what just happened?"

**Fix:** A "crisis mode" / "quick look" view — single-screen summary of last 5 events, current
PTT state, last recognized intent, and whether it succeeded or was blocked. Accessible via
keyboard shortcut even from the system tray.

**4. Error Recovery Is Completely Absent.**
When audio capture drops, DCS disconnects, or the agent service crashes: status pills flip red
and nothing else happens. No toast, no recovery suggestion, no "reconnecting..." state.
The report mentions toasts as a nicety. It is the difference between a pilot knowing to restart
audio capture vs. wondering for 10 minutes why Jarvis stopped responding.

**5. Typography Is Wrong for the Context.**
Inter is a screen-optimized font for web apps, not for an operational tool used under pressure.

**Fix:** Use a condensed geometric sans for navigation/labels (Barlow Condensed, DIN Condensed) —
the narrowness recovers horizontal space in the 250px sidebar and gives a cockpit-instrument feel.
Keep Fira Code for all data values (frequencies, altitudes, trace IDs, timestamps). This creates
a clear visual grammar: **humanist labels, monospace values.**

**6. Color Scheme Has No Semantic Discipline.**
`--accent` (#4dabf7, light blue) is used for the active sidebar item AND the Pilot speaker badge
AND `Agent: RESPONDING` — three different semantic meanings sharing one color.

**Fix:** Assign colors to roles:
- Amber/yellow: pilot activity (PTT transmitting, pilot speaking) — "transmission" in radio contexts
- Green: system healthy, intent matched, command confirmed
- Red: error, failed, blocked
- Cyan: Jarvis AI activity, agent responses
- White/dim: neutral status, labels
- Reserve blue exclusively for interactive elements (buttons, links)

**7. No Compact "Flying Mode" Window.**
When minimized, there should be a small always-on-top HUD window (~400x120px) for dual-monitor
setups showing PTT state, last recognition, agent state, and a "go back to full UI" button.
Not the VR overlay — a desktop companion.

**8. Desktop-to-VR Transition Is Not Designed.**
No "I'm about to go VR" signal to the app. No "last check" that the overlay initialized. No way
to adjust the overlay while in VR without removing the headset. When VR activates, the app should
lock non-essential polling, show a compact "VR Session Active" overlay on desktop, and provide
one-click "Adjust Overlay" that reverts to full settings without disrupting the VR connection.

**9. Spatial Audio Is Missing From All Recommendations.**
The VR overlay is entirely visual, but you cannot look at the overlay while looking at instruments.
Short, distinctive audio earcons (sub-100ms) would be more reliable than visual overlays for
critical notifications:
- Recognition confirmed: one clean tone
- Intent blocked: a distinct two-tone pattern
- Warning-severity: a more urgent audio cue

These are not voice readbacks — they're audio feedback signals that tell the pilot "your command
was heard" without requiring visual focus shift.

**10. VR Accessibility Is Not Addressed.**
Green/red status model is invisible to ~8% of male users (deuteranopia), worsened by HMD lens
color shift. Shape coding (circle for OK, triangle for warning, X for error) must accompany all
color-coded states. Font size exposed in pixels-in-atlas-space rather than perceived angular size.
Any positional animation in VR (slide, scale, bounce) is a motion sickness vector — opacity-only
is safe.

**11. Post-Flight Review as a Learning Tool.**
The 100-message ring buffer means after a 45-minute mission, only the last ~5 minutes survive.
New DCS pilots learning radio procedures could review full sessions to see what worked.
The timeline is not just a debugging tool — it's a training tool.

### UX Rethinks

**1. Abandon Tabs for the Primary Pre-Flight Screen.**
The opening screen should not be a tab within a tab bar. It should be the **only** thing the pilot
sees when opening the app — a full-window Launch Readiness dashboard. Settings and debug are
revealed by clicking into subsections. The navigation model becomes:
`Home (pre-flight) → Configure → Monitor → Debug`, not a flat sidebar.

Think less like a settings app, more like a pre-flight checklist app that happens to have settings.

**2. VoiceHudView + ActionFeedbackView Should Merge into "Command Inspector."**
These two views are consumed exclusively to understand what happened. Currently, understanding one
failed command requires checking both tabs. They should display the recognition → dispatch →
completion pipeline as a connected sequence for each PTT event.

**3. Settings Should Be Contextual, Not Separate Pages.**
When the pilot sees "PTT Bindings: 0/4 BOUND" on Launch Readiness, clicking it should deep-link
directly to PTT binding capture inline as a drawer, not navigate through Settings → Audio sub-tab
→ find PTT bindings. The settings tab becomes a fallback for advanced configuration, not the
primary path.

**4. The Footer Is Wasted Real Estate.**
GlobalStatusBar shows PTT state and Agent state — duplicating the header. It should be a persistent
micro-timeline ticker of the last 3 events: `14:32 | TX1 | request startup | Confirmed`.

**5. VR Zone Visualizer Needs a First-Person Mental Model.**
The current 300x300px square grid represents a 3D cylindrical space. A pilot looking at this grid
has no intuition for how it maps to what they see through the headset. Replace with a
landscape-aspect-ratio viewport (16:9, simulating HMD FOV) with a faint horizon line indicating
where zones fall relative to eye level.

---

## Architecture Perspective

### Arch Agreements

**1. App.tsx god component is the root cause — but ranked too low.**
The report ranks state extraction 13th (last). It should be 2nd. Every other UX improvement
(unified timeline, launch readiness, VR profiles) becomes dramatically easier once state is
properly partitioned. Building a unified timeline on top of current prop-drilling means threading
even more props through App.tsx.

**2. VR style overrides disconnection is confirmed and is ~30 lines to fix.**
In `VrBridge::with_components()`, after `let style = preset.base_config();`, apply
`settings.style_overrides` with hex-to-RGBA conversion.

**3. Unified timeline concept is correct, but needs backend ownership.**
A frontend ring buffer is a debugging toy. A backend event log is a flight recorder.

### Arch Disagreements

**1. Polling is not "tech debt" — it's a data flow architecture problem.**
The report lists "no adaptive polling backoff" as Medium-priority tech debt. The current system
has 6 independent polling loops generating ~25 IPC round trips per second. Each `invoke()` crosses
the Tauri boundary with serialization overhead, and `get_core_state` acquires a read lock on the
entire WorldModel RwLock.

The backend already demonstrates the correct pattern — `wiring.rs` pushes transcript and agent
status via Tauri `emit()`. The same approach should be extended to all server-authoritative state.
This eliminates 4 of 6 polling loops and is foundational, not cosmetic.

**2. The report says "No VR headset consumer" — but the OpenXR layer exists.**
`openxr-layer/src/overlay_renderer.cpp` intercepts `xrEndFrame` and appends quad composition
layers from shared memory. This works with any OpenXR runtime (SteamVR, WMR, Oculus). The gap
is not "no consumer" — it's installation/registration of the layer and integration testing.

### Arch Missing

**1. Three categories of state are mixed together — needs separation.**

| Category | Examples | Should Be |
|----------|----------|-----------|
| Server-authoritative | coreState, processStatus, pttState, audioCaptureStatus | **Pushed from backend** via Tauri events, never polled |
| Push-based streams | uxEvents, pttSession, partialText, messages, agentStatus | **Already event-driven** (custom hooks) — but stored in App.tsx state instead of dedicated stores |
| Local UI state | activeTab, loading, stateViewerOpen, devPttOverrides | **Component state** — fine as-is |

**Prescription:** Convert Category A from poll to push (3 new Tauri event channels). Extract
Category B into zustand stores. Category C stays in components. App.tsx becomes a 50-line shell.

**2. Backend should own the event log, not the frontend.**
The 100-message ring buffer in React state is volatile. `CoreRuntime` already has an `EventLogger`
and a `revision` counter. Extend it to write a structured event stream (JSON-lines or SQLite).
Add a `get_session_events(filter, offset, limit)` Tauri command. Frontend becomes a paginated
reader, not an accumulator.

**3. VR bridge has no flight-phase awareness.**
VrBridge is write-only (payload in, pixels out) with no feedback from the world model. For
DND/flight-phase gating, pass a `watch::Receiver<FlightPhase>` into `VrOverlayHandle` so the VR
thread can suppress non-warning overlays during APPROACH/LANDING/COMBAT. The `watch` channel
pattern is already used for `ActiveTx` in wiring.rs.

### Arch Rethinks

**1. Convert poll-based state to push-based — this unblocks everything.**
Add Tauri event channels for:
- `world-model-changed` (emitted on revision increment — backend already tracks this)
- `audio-health` (emitted at 10Hz when capture is active)
- `ptt-state-changed` (emitted on transitions, not polled at 200ms)

This eliminates 4 of 6 polling loops and makes every downstream feature easier.

**2. Extract frontend state into 3 domain stores.**

```
useWorldStore    — server state, fed by push events
useSessionStore  — event streams (UX events, PTT sessions, partials, transcript)
useUiStore       — activeTab, modals, copy feedback
```

App.tsx becomes a thin shell that wires stores to layout components.

**3. Core as an optional standalone service (long-term).**
The ideal architecture separates "running the flight assistant" from "displaying its UI":

```
naval-aviation-core (library)
  |
  +-> CoreService (standalone process, WebSocket API)
  |     +-> OpenXR layer (shared memory consumer)
  |     +-> CLI consumer
  |     +-> Remote monitoring (web dashboard)
  |
  +-> Tauri shell (thin wrapper, UI only)
        +-> React frontend (thin rendering layer)
```

A pilot in VR-only mode should not need the desktop window. The Tauri app becomes a convenience
wrapper, not a requirement. Pragmatically, use a hybrid: keep in-process as default, expose the
existing WebSocket API for optional headless/remote access.

**4. VR widget extensibility — closed enum limits growth.**
Current `VrWidget` enum is closed (Subtitle, CommsCard, Checklist). Adding a widget type
(radar warning, fuel gauge, kneeboard) requires modifying the core enum, atlas renderer, bridge,
and layout engine. Medium-term: define a `WidgetRenderer` trait for pluggable widget types.

**5. VR overlay should NOT be a separate process.**
The current shared-memory IPC between Rust producer and C++ OpenXR layer is the right boundary.
A separate process adds lifecycle management, failure modes, and latency. Instead, focus on:
- Ensuring the OpenXR layer DLL is correctly registered as an implicit API layer
- Adding VR overlay health check (verify shared memory is being consumed via heartbeat)
- Fixing style overrides plumbing

---

## Revised Priority Matrix

Incorporating both perspectives, with original report priority for comparison:

| # | Item | Original | UX Priority | Arch Priority | Revised |
|---|------|----------|-------------|---------------|---------|
| 1 | Fix broken style overrides (or hide the UI) | P2 | **P0** | **High** | **P0** |
| 2 | Fix DashboardView "always OK" core service bug | Low | **P0** | — | **P0** |
| 3 | Convert poll-based state to push (3 new event channels) | — | — | **High** | **P1** |
| 4 | Extract App.tsx state into domain stores | P13 | — | **High** | **P1** |
| 5 | First-run onboarding wizard | — | **P1** | — | **P1** |
| 6 | Error toast/notification system | P5 | **P1** | — | **P1** |
| 7 | DND / flight-phase overlay gating | P6 | **P1** | **Medium** | **P1** |
| 8 | Sidebar grouping + home screen redesign | P3 | **P1** | — | **P2** |
| 9 | VR Profiles (Tier 1/2) | P1 | **P2** | **Medium** | **P2** |
| 10 | Launch Readiness dashboard (full-window home) | P4 | **P1** | — | **P2** |
| 11 | Audio earcons for VR recognition feedback | — | **P2** | — | **P2** |
| 12 | Backend-owned event log (SQLite/JSONL) | — | — | **Medium** | **P2** |
| 13 | Unified Session Timeline + search | P7 | **P2** | **Medium** | **P3** |
| 14 | Semantic color discipline | — | **P2** | — | **P3** |
| 15 | Compact always-on-top flying-mode HUD | — | **P2** | — | **P3** |
| 16 | Urgency-based opacity model | P9 | **P3** | — | **P3** |
| 17 | Contextual settings / deep links from dashboard | — | **P3** | — | **P3** |
| 18 | Callability view ("What Can I Say?") | P10 | **P2** | — | **P3** |
| 19 | Widget appearance fade-in (not fade-out) | P8 | **P3** | — | **P4** |
| 20 | Keyboard shortcuts + command palette | P11 | **P4** | — | **P4** |
| 21 | VR zone visualizer as 16:9 FOV preview | — | **P3** | — | **P4** |
| 22 | Typography overhaul (condensed sans + monospace values) | — | **P3** | — | **P4** |
| 23 | Core as optional standalone service | — | — | **Low** | **P5** |
| 24 | VR widget extensibility (WidgetRenderer trait) | — | — | **Low** | **P5** |
| 25 | Profile export/import | P14 | — | — | **P5** |

---

## Key Corrections to Original Report

1. **"No VR headset consumer"** — Incorrect. The OpenXR implicit API layer at
   `openxr-layer/src/overlay_renderer.cpp` already exists and intercepts `xrEndFrame` to inject
   quad composition layers from shared memory. The gap is integration testing and layer
   registration, not a missing consumer.

2. **DashboardView core service bug** — Upgraded from Low to P0. The switch statement returns
   "Running (in-process)" in every branch including `Failed`, which means a crashed core service
   reports as healthy. This is a correctness defect, not tech debt.

3. **App.tsx state extraction** — Upgraded from P13 to P1. Both perspectives agree this is
   foundational — every UX improvement built on top of the current architecture compounds the
   prop-drilling problem.

4. **Polling → Push** — Not mentioned in original report. The 6 polling loops generating ~25 IPC
   round trips per second are an architectural problem, not a tuning problem. The backend already
   has the broadcast channel infrastructure to push. This is the highest-leverage backend change.

5. **Widget dismiss animation** — Reversed. The report says 500ms fade-out. UX perspective says
   fade-in on appear (200ms), immediate dismiss with brief flash (50-100ms). VR dismiss should
   not draw the eye to departing content.

6. **First-run experience** — Entirely missing from original report. The most common failure point
   for new users.
