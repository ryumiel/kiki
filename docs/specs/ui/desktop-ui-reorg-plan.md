# Desktop UI Reorganization Plan

> Status: proposed
> Scope: restructure the desktop UI from a 12-view sidebar+content layout into an Operations Console with AWACS-style Mission Feed

This document is the implementation plan for the desktop UI reorganization. It describes the concrete steps, file movements, new components, and backend changes required to transform the current flat view layout into an Operations Console shell with three primary views and four auxiliary panels.

For the current desktop UI spec, see `desktop-ui.md`. For UI data models and state ownership, see `ui-data-models.md`.

## Motivation

The current desktop UI has 12 views behind a sidebar. Several views overlap in purpose (SystemHealthView vs LaunchReadinessView, TranscriptView vs SessionTimelineView), and the sidebar does not scale well as surfaces grow. The reorganization consolidates these into a shell with three primary views and four auxiliary panels, reducing cognitive load and eliminating redundant surfaces.

The target layout is an "Operations Console" with an AWACS-style Mission Feed as the primary in-flight surface.

## Current Structure

```
desktop/src/
├── components/
│   ├── layout/
│   │   ├── GlobalHeader.tsx
│   │   ├── GlobalStatusBar.tsx
│   │   ├── MainLayout.tsx
│   │   └── Sidebar.tsx              # ViewTab type lives here
│   ├── views/
│   │   ├── ActionFeedbackView.tsx
│   │   ├── CallabilityView.tsx
│   │   ├── DashboardView.tsx
│   │   ├── LaunchReadinessView.tsx
│   │   ├── RadioPanelView.tsx
│   │   ├── SessionTimelineView.tsx
│   │   ├── SettingsView.tsx
│   │   ├── SystemHealthView.tsx
│   │   ├── TelemetryView.tsx
│   │   ├── TranscriptView.tsx
│   │   └── VoiceHudView.tsx
│   ├── settings/
│   │   ├── SettingsTab.tsx
│   │   └── VrOverlaySettings.tsx
│   ├── audio/
│   │   └── AudioPttTab.tsx
│   ├── intents/
│   │   └── IntentTestingTab.tsx
│   ├── overlay/                     # VR overlay widgets
│   ├── StateViewerModal.tsx
│   ├── ErrorBoundary.tsx
│   └── toast/
├── stores/
│   ├── worldStore.ts
│   ├── sessionStore.ts
│   ├── uiStore.ts                   # imports ViewTab from Sidebar.tsx
│   ├── toastStore.ts
│   ├── types.ts
│   └── index.ts
├── types/
│   └── ux-events.ts
├── core/
├── hooks/
└── lib/
```

## Target Structure

```
desktop/src/
├── components/
│   ├── shell/                       # App chrome (replaces layout/)
│   │   ├── AppShell.tsx             # Primary + aux split pane orchestrator
│   │   ├── GlobalHeader.tsx         # Connection pills, brand, reconnect
│   │   ├── GlobalStatusBar.tsx      # PTT state, Rio status, flight data
│   │   ├── TabBar.tsx               # Primary view tabs
│   │   └── AuxToolbar.tsx           # Auxiliary panel toggle buttons
│   ├── views/                       # Primary views
│   │   ├── PreflightView.tsx        # Renamed LaunchReadinessView
│   │   ├── MissionFeedView.tsx      # New AWACS console composite view
│   │   └── SettingsView.tsx         # Unchanged orchestrator
│   ├── panels/                      # Auxiliary panels
│   │   ├── RadioPanel.tsx           # From RadioPanelView
│   │   ├── CallabilityPanel.tsx     # From CallabilityView
│   │   ├── TelemetryPanel.tsx       # From TelemetryView + Dashboard
│   │   └── IntentLabPanel.tsx       # From IntentTestingTab
│   ├── settings/                    # Settings sub-components (consolidated)
│   │   ├── SettingsTab.tsx
│   │   ├── AudioPttTab.tsx          # Moved from audio/
│   │   └── VrOverlaySettings.tsx
│   ├── shared/                      # Shared components
│   │   ├── DevPttControls.tsx       # Extracted from TranscriptView + SessionTimelineView
│   │   ├── ErrorBoundary.tsx
│   │   ├── StateViewerModal.tsx
│   │   └── toast/
│   └── overlay/                     # VR overlay widgets (unchanged)
├── stores/
│   ├── worldStore.ts
│   ├── sessionStore.ts              # + radio message subscription
│   ├── uiStore.ts                   # + primaryView, activeAuxPanel
│   ├── toastStore.ts
│   ├── types.ts
│   └── index.ts
├── types/
│   ├── ux-events.ts
│   └── navigation.ts               # ViewTab, PrimaryView, AuxPanel
├── core/
├── hooks/
└── lib/
```

## Implementation Phases

### Phase 1: Foundation (No Visible Changes)

Phase 1 fixes structural problems and adds backend plumbing without changing any user-visible behavior.

#### Step 1: Extract `ViewTab` type to `types/navigation.ts`

`uiStore.ts` currently imports `ViewTab` from `components/layout/Sidebar.tsx`. This is a circular dependency — a store importing from a component.

- Create `desktop/src/types/navigation.ts`
- Move `ViewTab` type from `Sidebar.tsx` to `navigation.ts`
- Add new types:
  ```ts
  type PrimaryView = "preflight" | "mission-feed" | "settings"
  type AuxPanel = "radio" | "callability" | "telemetry" | "intent-lab"
  ```
- Update imports in `uiStore.ts` and `Sidebar.tsx` to point to `types/navigation.ts`

#### Step 2: Extract shared `DevPttControls`

Dev PTT controls are currently duplicated in `TranscriptView.tsx` and `SessionTimelineView.tsx`.

- Create `desktop/src/components/shared/DevPttControls.tsx`
- Extract the shared PTT control strip into this component
- Update both views to import from the shared location

#### Step 3: Consolidate settings sub-components

`AudioPttTab.tsx` lives in `components/audio/` separately from the other settings components.

- Move `components/audio/AudioPttTab.tsx` to `components/settings/AudioPttTab.tsx`
- Update imports in `SettingsView.tsx`
- Delete `components/audio/` directory if empty after the move

#### Step 4: Add `radio-message-received` backend plumbing

The Mission Feed needs structured radio traffic. The VAICOM task already processes radio messages but does not forward them through the event bus.

Rust changes (~80 lines):

- `crates/kiki-runtime/src/event_bus.rs` — add `RuntimeEvent::RadioMessageReceived` variant carrying the structured `RadioEvent` fields (sender, receiver, text, eventId, eventKey, timestamp)
- `crates/kiki-runtime/src/runtime/vaicom_task.rs` — forward parsed radio messages to the event bus as `RadioMessageReceived` events
- `crates/kiki-desktop/src/wiring.rs` — subscribe to `RadioMessageReceived` and emit a `"radio-message-received"` Tauri IPC event to the frontend

TypeScript changes (~30 lines):

- `desktop/src/stores/sessionStore.ts` — subscribe to the `"radio-message-received"` Tauri event and store radio messages in session state

### Phase 2: Shell Transformation

Phase 2 replaces the sidebar+content layout with the Operations Console shell. After this phase, all existing views still work but navigation changes from sidebar to tab bar + auxiliary toolbar.

#### Step 5: Build `AppShell` layout

New component replacing `MainLayout.tsx`.

- Create `desktop/src/components/shell/AppShell.tsx`
- Supports: tab bar (top), primary content area, optional auxiliary panel (right split pane), global header, global status bar
- Use `react-resizable-panels` or equivalent for the split pane between primary content and auxiliary panel
- Move `GlobalHeader.tsx` and `GlobalStatusBar.tsx` from `layout/` to `shell/`

#### Step 6: Build `TabBar`

Top navigation bar replacing the sidebar for primary navigation.

- Create `desktop/src/components/shell/TabBar.tsx`
- Three primary view tabs: Preflight, Mission Feed, Settings
- Reads `primaryView` from `uiStore`

#### Step 7: Build `AuxToolbar`

Toggle buttons for auxiliary panels.

- Create `desktop/src/components/shell/AuxToolbar.tsx`
- Four toggle buttons: Radio, Callability, Telemetry, Intent Lab
- Reads and writes `activeAuxPanel` from `uiStore`
- Can live in the header area or as a secondary bar below the tab bar

#### Step 8: Update `uiStore`

- Add `primaryView: PrimaryView` state (default: `"preflight"`)
- Add `activeAuxPanel: AuxPanel | null` state (default: `null`)
- Migrate from `activeTab` to the new navigation model
- Support keyboard shortcuts for switching primary views and toggling auxiliary panels

#### Step 9: Refactor `App.tsx` routing

- Replace the flat `activeTab` conditional chain with a `PrimaryViewRenderer` + `AuxPanelRenderer` pattern
- `PrimaryViewRenderer` maps `primaryView` to the correct view component
- `AuxPanelRenderer` maps `activeAuxPanel` to the correct panel component or renders nothing

### Phase 3: Mission Feed

Phase 3 builds the new Mission Feed view — the primary in-flight surface. This is the most complex phase and introduces new functionality.

#### Step 10: Build `MissionFeedView`

Evolve from `SessionTimelineView` into the AWACS console layout.

- Create `desktop/src/components/views/MissionFeedView.tsx`
- Two-zone layout: conversation feed (left, ~65%) + event gutter (right, ~35%)
- Merge data from four streams: user speech, Rio speech, radio traffic (from Step 4), notable events
- The event gutter auto-collapses when an auxiliary panel opens to preserve screen real estate

#### Step 11: Conversation threading

- Auto-group exchanges by `traceId`: pilot speaks, recognition fires, tool dispatches, Kiki responds
- Collapsible exchange blocks
- Successful tool request/response pairs collapse to a single summary line by default

#### Step 12: Event gutter

- Compact monospace log with category badges (ACT/SYS/VOX)
- Color-coded by severity
- Cross-highlights with conversation feed entries on hover
- Auto-collapses when an auxiliary panel opens

#### Step 13: Filter system

- Category filter chips: VOICE, RADIO, ACTIONS, SYSTEM
- Severity filter
- "Conversation only" quick-filter that hides the event gutter and shows only speech exchanges
- Text search with debounce

#### Step 14: Interaction patterns

- Click-to-expand detail panels for any feed entry
- Hover metadata tooltips
- Pin important entries
- Auto-scroll with manual override (scroll up to pause, button to resume)
- "Jump to latest" button
- Keyboard navigation (arrow keys to move focus, Enter to expand)

### Phase 4: View Consolidation

Phase 4 removes the views that are now redundant. Each deletion is safe because the functionality has been absorbed by a surviving component.

#### Step 15: Absorb SystemHealthView into PreflightView

`LaunchReadinessView` already contains all `SystemHealthView` checks plus the mic test and "Go Fly" button. `SystemHealthView` adds nothing that `PreflightView` (renamed `LaunchReadinessView`) does not already cover.

- Rename `LaunchReadinessView.tsx` to `PreflightView.tsx`
- Delete `SystemHealthView.tsx`

#### Step 16: Absorb Dashboard into Telemetry panel

- Move service controls (Rio start/stop) from `DashboardView` into `TelemetryPanel` (the auxiliary panel version of `TelemetryView`)
- Move flight data display (phase, airspeed, altitude) from `DashboardView` into `GlobalStatusBar`
- Delete `DashboardView.tsx`

#### Step 17: Delete absorbed views

These views are fully subsumed by `MissionFeedView`:

- Delete `TranscriptView.tsx` — conversation stream is in the Mission Feed conversation zone
- Delete `VoiceHudView.tsx` — PTT status and recognition are in the Mission Feed and status bar
- Delete `ActionFeedbackView.tsx` — tool lifecycle events are in the Mission Feed event gutter

#### Step 18: Remove old Sidebar

- Delete `components/layout/Sidebar.tsx`
- Delete `components/layout/MainLayout.tsx`
- Delete `components/layout/` directory
- Remove the old `ViewTab` type if it still exists in `Sidebar.tsx` (should already be in `types/navigation.ts` from Step 1)

### Phase 5: Polish

#### Step 19: Update tests

- Remove tests for deleted views (SystemHealthView, DashboardView, TranscriptView, VoiceHudView, ActionFeedbackView)
- Add tests for new components: MissionFeedView, AppShell, TabBar, AuxToolbar
- Update any integration or snapshot tests that reference the old sidebar navigation

#### Step 20: Update CSS

- Consolidate styles — remove dead CSS for removed views
- Add styles for the shell layout, split pane, Mission Feed zones, event gutter, filter chips
- Verify responsive behavior at different window sizes

#### Step 21: Keyboard shortcuts

- Map Ctrl+1/2/3 to primary views (Preflight, Mission Feed, Settings)
- Map Ctrl+Shift+1/2/3/4 to auxiliary panels (Radio, Callability, Telemetry, Intent Lab)
- Preserve existing shortcuts where they map cleanly to the new navigation model

## Backend Changes Required

```
crates/kiki-runtime/src/event_bus.rs         # Add RuntimeEvent::RadioMessageReceived variant
crates/kiki-runtime/src/runtime/vaicom_task.rs  # Forward RadioEvent via event bus
crates/kiki-desktop/src/wiring.rs            # Emit "radio-message-received" Tauri IPC event
```

These changes are isolated to Phase 1, Step 4. They do not affect any existing event bus consumers or Tauri event subscribers.

## Risk Assessment

| Phase | Risk | Rationale |
| --- | --- | --- |
| Phase 1 | Low | Mechanical refactoring and new plumbing. No visible changes. |
| Phase 2 | Medium | Shell transformation changes routing for every view. All navigation paths must be retested. |
| Phase 3 | Medium | Mission Feed is new functionality with a complex two-zone layout and four merged data streams. |
| Phase 4 | Low | Deletion of redundant views. Each deletion is safe only after its replacement is confirmed working. |
| Phase 5 | Low | Test and CSS cleanup. No behavioral changes. |

Mitigations:

- Each phase is independently testable. Phase 1 changes nothing visible. Phase 2 can be verified before Phase 3 starts.
- Phase 4 deletions are blocked on Phase 3 completion — do not delete views until their replacement is live and tested.
- The split between primary views and auxiliary panels means each can be developed and tested independently.

## Canonical References

- `desktop-ui.md` — current desktop UI spec (this plan supersedes the structural layout described there)
- `ui-data-models.md` — UI state and event models consumed by the new components
- `ui-state-matrix.md` — loading/empty/error states that must be preserved in the new layout
- `../../arch/ui-observability.md` — UI signal ownership and pilot-feedback boundaries
- `../../../desktop/src/App.tsx` — current routing entry point
- `../../../desktop/src/components/layout/` — current shell components being replaced
- `../../../desktop/src/components/views/` — current views being reorganized
- `../../../desktop/src/stores/uiStore.ts` — navigation state being extended
