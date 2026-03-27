# Desktop UI Spec

> Status: active spec
> Scope: desktop Operations Console surfaces, actions, consumed data, and expected states

This document specifies the intended desktop UI behavior for Kiki. It covers the Operations Console shell, primary views, auxiliary panels, and cross-cutting feedback surfaces.

This is a product/spec document, not an implementation guide. It names the current data dependencies and surface groupings so design and implementation stay aligned.

## Desktop UI Boundaries

Desktop UI is the operator-facing control surface for the system before, during, and after a flight session. It is broader than the VR UI and is expected to support:

- readiness checks before entering VR
- live monitoring during flight
- configuration of audio, PTT, and VR settings
- detailed inspection and troubleshooting
- developer/test tooling

Desktop UI is structured into four groups:

1. Operations Console shell (global header, tab bar, auxiliary panel toolbar, status bar)
2. primary views (Preflight, Mission Feed, Settings)
3. auxiliary panels (Radio, Callability, Telemetry, Intent Lab)
4. cross-cutting feedback (toasts, modals, error boundaries)

## Shell Model — Operations Console

The desktop app uses an Operations Console layout. There is no sidebar. Navigation is split between a tab bar for primary views and a toolbar for auxiliary panels.

### Global Header

- Purpose: persistent app identity and connection summary
- UI type: status shell
- Primary content:
  - Kiki brand
  - app version
  - DEV mode badge
  - status pills for Core, DCS, VAICOM, and Rio
  - reconnect banner with retry action when reconnecting
- Data consumed:
  - `worldStore.coreState`
  - `worldStore.coreConnected`
  - `worldStore.reconnecting`
  - `worldStore.reconnectAttempt`
  - `uiStore.appVersion`
  - `uiStore.appMode`
- Source and transport:
  - Tauri commands during startup for version and app mode
  - world-model and heartbeat-backed runtime state for connectivity
- Notes:
  - header pills distinguish waiting vs previously-seen-but-lost state
  - reconnect banner is user-visible and actionable

### Tab Bar

- Purpose: switch between the three primary views
- UI type: top tab strip
- Tabs:
  - Preflight
  - Mission Feed
  - Settings
- Behavior:
  - exactly one tab is active at a time
  - tab selection replaces the primary content area
  - keyboard shortcuts switch tabs directly
- Notes:
  - replaces the former sidebar navigation
  - tab order reflects mission workflow: prepare, fly, configure

### Auxiliary Panel Toolbar

- Purpose: toggle auxiliary panels alongside the primary view
- UI type: toggle button strip
- Buttons:
  - Radio
  - Callability
  - Telemetry
  - Intent Lab
- Behavior:
  - each button toggles its panel open or closed
  - at most one auxiliary panel is open at a time; opening one closes the previous
  - the open panel renders as a resizable split pane to the right of the primary view
  - toggling a panel does not change the active primary tab
- Notes:
  - auxiliary panels are available regardless of which primary tab is active
  - the toolbar may live inside the tab bar row or directly below it

### Global Status Bar

- Purpose: persistent footer telemetry for PTT and Rio state
- UI type: telemetry strip
- Primary content:
  - idle / listening / TX status
  - active or listening channel
  - Rio state badge
- Data consumed:
  - `sessionStore.pttState`
  - `sessionStore.rioStatus`
  - `worldStore.coreState` (flight data: airspeed, altitude, phase)

## Primary Views

### Preflight Check

- Purpose: interactive go/no-go checklist before entering a mission or headset
- Evolved from: LaunchReadinessView. Absorbs SystemHealthView.
- UI type: readiness checklist
- Primary sections:
  - summary banner (all-go / issues detected)
  - Core API status
  - DCS-BIOS status
  - VAICOM status
  - Rio status
  - Audio Capture health
  - Audio Level indicator
  - PTT Bindings status
  - Audio Drops counter
  - process health entries
  - VR compositor and overlay renderer health
  - microphone test flow
  - "Go Fly" dismiss action
- Data consumed:
  - `worldStore.coreState`
  - `worldStore.coreConnected`
  - `sessionStore.pttState`
  - `sessionStore.audioHealth`
  - `uiStore.vrHealth`
  - process status from Tauri commands
- Primary actions:
  - route to Telemetry panel
  - route to Settings > Audio & PTT
  - microphone test flow
  - "Go Fly" dismiss (switches to Mission Feed tab)
- Derived states:
  - waiting for data
  - all systems go
  - one or more issues detected
  - capture active but zero signal
  - VR liveness unavailable

### Mission Feed

- Purpose: unified operational view during flight — the core surface for monitoring voice exchanges, radio traffic, system events, and tool execution
- Evolved from: SessionTimelineView. Absorbs TranscriptView, VoiceHudView, ActionFeedbackView.
- UI type: AWACS Console (two-zone mission feed)

#### Layout — Two-Zone Split

The Mission Feed divides its content area into two zones:

- **Conversation Feed** (left, ~65% width): chronological stream of Pilot speech, Kiki responses, and DCS radio traffic. Rendered in a clean, readable style resembling a military comms transcript.
- **Event Gutter** (right, ~35% width): compact log of tool dispatches, system events, warnings, and debug information in monospace format. Scrolls independently from the conversation feed.

#### Gutter and Auxiliary Panel Interaction

- When no auxiliary panel is open: conversation feed + event gutter (default two-zone layout)
- When an auxiliary panel is open: event gutter auto-collapses; conversation feed + auxiliary panel fill the space
- Design rule: Mission Feed always has at most one companion column (conversation feed plus either the event gutter or an auxiliary panel, never both)

#### Cross-Highlighting

The conversation feed and event gutter are linked by timestamp and traceId. Hovering or selecting an entry in one zone highlights the corresponding entries in the other zone.

#### Stream Color Coding

- Pilot speech: `#4dabf7` (accent blue)
- Kiki speech: `#4cd964` (success green)
- Radio traffic: `#e8a838` (amber gold)
- System/tool events: `#8b8ba0` (muted gray)

#### Conversation Threading

Exchanges (pilot speaks, Kiki responds, tool executes) auto-group by traceId into collapsible blocks. Successful tool dispatch/complete pairs collapse to a single summary line. Repeated system events of the same kind collapse with a count badge.

#### Density Management

- PTT-active state renders as a persistent "TRANSMITTING" bar pinned at the bottom of the conversation feed
- Category filter chips: VOICE, RADIO, ACTIONS, SYSTEM
- VOICE covers both pilot speech and Kiki responses (the conversational exchange)
- RADIO covers DCS radio traffic from VAICOM
- ACTIONS covers tool lifecycle events (dispatched, completed, blocked)
- SYSTEM covers debug and system events (audio backpressure, connection changes)
- Severity filter: ALL | WARNINGS+ | ERRORS ONLY
- Quick filter: "Conversation only" (shows VOICE + RADIO, hides ACTIONS and SYSTEM noise)

#### Interaction

- Click-to-expand detail on any entry
- Hover for metadata tooltip (traceId, timestamp, duration)
- Pin important entries (pinned entries persist at top of feed)
- Auto-scroll with manual override; "Jump to latest" button appears when scrolled up
- Search toolbar with text filter across all entries
- Export action for session log

#### Data Consumed

- `sessionStore.messages` (speaker="Pilot") — user speech entries
- `sessionStore.messages` (speaker="Kiki") — Rio response entries
- `sessionStore.partialText` — live recognition partial text
- `sessionStore.rioStatus` — Rio state (listening, processing, responding)
- `sessionStore.uxEvents` — 7 event kinds: tool dispatched, tool completed, tool blocked, intent matched, no-match, fallback engaged, ambiguous recipient
- `sessionStore.pttState` — PTT session state for transmitting bar
- DCS radio traffic via `radio-message-received` Tauri IPC channel — structured VAICOM RadioEvent forwarded from the Rust backend
- Historical session events from command API (for pagination)

#### Source and Transport

- `recognition-partial` event channel
- `ptt-session` event channel
- `ux-event` event channel
- `radio-message-received` event channel (new; requires ~80 lines of Rust backend work to forward structured VAICOM RadioEvent)
- Tauri command API for historical event queries

#### Derived States

- empty feed (no session activity yet)
- transmitting (PTT active)
- listening with live partials
- active conversation (recent exchanges flowing)
- no intent matched
- fallback engaged
- ambiguous recipient detected
- filtered results (subset visible due to active filters)
- historical load error
- auto-scroll disabled while user inspects older content
- radio stream unavailable (VAICOM disconnected; radio filter chip suppressed or shows degraded indicator)

### Settings

- Purpose: editable configuration organized into sub-tabs
- UI type: tabbed settings panel
- Sub-tabs:
  - General
  - Audio & PTT
  - VR Overlay Settings

#### General (Sub-Tab)

- Purpose: editable environment and product configuration
- UI type: config table
- Primary sections:
  - API Keys & Secrets
  - Voice & Model
  - Network
  - DCS Paths
  - Services
- Data consumed:
  - settings file data
  - environment-backed config data
- Primary actions:
  - click-to-edit value
  - save
  - cancel
- Notes:
  - secrets are treated differently than non-secret values
  - row-level value type is user-visible

#### Audio & PTT (Sub-Tab)

- Purpose: configure capture/output hardware, per-lane volumes, and PTT bindings
- UI type: device control panel + binding matrix
- Primary sections:
  - input device and level
  - output device and sample playback
  - Rio/SFX/System volume lanes
  - capture status and start/stop control
  - aircraft selector
  - listening-for-input banner
  - TX slot rows with action buttons
- Data consumed:
  - device enumeration from startup commands
  - current audio health
  - stored settings
  - aircraft list
  - aircraft TX slot definitions
  - current PTT bindings
  - binding-captured events
- Derived states:
  - capture running vs stopped
  - sample playback error
  - live RMS visualization while capture is active
  - listening for binding capture
  - no binding
  - active TX indicator
  - clear or bind action available

#### VR Overlay Settings (Sub-Tab)

- Purpose: configure the VR HUD from desktop
- UI type: visual layout editor
- Primary sections:
  - live preview toggle and launch control
  - profile selector
  - theme and geometry settings
  - DND phase configuration
  - 3x3 zone editor
  - widget controls
  - style overrides
  - earcons
  - accessibility
- Data consumed:
  - stored VR settings
  - profile metadata
  - preview process state
- Derived states:
  - loading settings
  - active built-in profile vs custom
  - live preview on/off
  - conflict or center-zone warnings in the grid editor

## Auxiliary Panels

Auxiliary panels open as a resizable split pane to the right of the active primary view. At most one is open at a time.

### Radio

- Purpose: live radio and recipient context for the mission
- UI type: mission/radio dashboard
- Primary sections:
  - mission information
  - radio frequency cards
  - contact roster
- Data consumed:
  - `unifiedState.comms`
- Derived states:
  - no radio data available
  - partial radio information with nullable frequencies or modulation
  - dense contact roster grouped by category

### Callability

- Purpose: show what the system can and cannot do right now
- UI type: capability browser
- Primary sections:
  - search/filter toolbar
  - Available group
  - Blocked group
- Data consumed:
  - capabilities/callability API responses
  - recipient classes list
- Derived states:
  - loading
  - disconnected/no data
  - available entries
  - blocked entries
  - cooldown countdown

### Telemetry

- Purpose: inspect runtime state, source connectivity, and service controls
- Evolved from: TelemetryView. Absorbs Dashboard service controls.
- UI type: inspector panel
- Primary sections:
  - connection summary (Core, DCS, VAICOM, Rio state)
  - service controls (Rio start/stop)
  - raw state actions (open state viewer modal, copy snapshot JSON)
- Data consumed:
  - `worldStore.coreState` (unified state snapshot)
  - `worldStore.coreConnected` (Core connectivity status)
  - source connectivity status
  - process status
- Primary actions:
  - open state viewer modal
  - copy snapshot JSON
  - Rio start/stop
- Derived states:
  - Core disconnected placeholder
  - copy confirmation
  - unknown when upstream data is unavailable
  - service failure with explicit reason text

### Intent Lab

- Purpose: validate recognition and intent mapping without normal flight flow
- UI type: test workbench
- Primary sections:
  - recipient class browser
  - intent browser
  - recognition test controls (live mic)
  - WAV fixture test section
  - result history
- Data consumed:
  - recipient classes
  - intents per class
  - WAV fixtures
  - test-recognition partials and results
- Derived states:
  - no class selected
  - listening active
  - WAV fixture under test
  - no fixtures available
  - bounded result history

## Cross-Cutting Elements

### State Viewer Modal

- Purpose: deep inspection of the current Core snapshot
- UI type: modal inspector
- Primary behavior:
  - opens from Telemetry panel
  - groups top-level sections
  - supports expand/collapse
  - closes via close button or Escape

### Toasts, Modals, and Error Boundaries

- Purpose: cross-cutting transient and failure feedback
- UI types:
  - toast stack
  - modal inspector
  - inline or root-level crash fallback
- Expected behaviors:
  - user actions may resolve in toasts instead of permanent screen changes
  - telemetry inspection uses a dedicated modal
  - screen-local failures should be isolated where possible
  - reconnecting is visible and actionable
  - save/failure/success notifications are visible without moving the user away from current context

### Dev PTT Controls

- Purpose: let developers or testers simulate PTT without the full normal path
- UI type: developer-only control strip
- Current surfaces:
  - Mission Feed
- Notes:
  - these controls are not primary user-facing product UI
  - they still need documented visibility and states because they affect screenshots, demos, and internal test flows

## Canonical References

- `../../../desktop/README.md`
- `../../arch/ui-observability.md`
- `desktop/src/App.tsx`
- `desktop/src/components/views/`
- `desktop/src/components/layout/`
- `desktop/src/components/settings/`
- `desktop/src/components/audio/`
- `desktop/src/components/intents/`
- `desktop/src/components/StateViewerModal.tsx`
- `desktop/src/components/toast/`
