# Desktop UI Spec

> Status: active spec
> Scope: desktop launcher surfaces, actions, consumed data, and expected states

This document specifies the intended desktop UI behavior for Kiki. It covers the launcher shell, operational views, configuration views, debug surfaces, and testing tools.

This is a product/spec document, not an implementation guide. It names the current data dependencies and surface groupings so design and implementation stay aligned.

## Desktop UI Boundaries

Desktop UI is the operator-facing control surface for the system before, during, and after a flight session. It is broader than the VR UI and is expected to support:

- readiness checks before entering VR
- live monitoring during flight
- configuration of audio, PTT, and VR settings
- detailed inspection and troubleshooting
- developer/test tooling

Desktop UI is structured into five groups:

1. shared shell elements
2. flight operations
3. configurations
4. debug and observability
5. testing and developer tools

## Shared Shell Elements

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

### Sidebar

- Purpose: high-level navigation across desktop surfaces
- UI type: nav rail
- Groups:
  - Pre-Flight
  - In-Flight
  - Monitor & Debug
- Notes:
  - keyboard shortcuts are part of the product behavior
  - Monitor & Debug may auto-collapse after a healthy initial cycle

### Global Status Bar

- Purpose: persistent footer telemetry for PTT and Rio state
- UI type: telemetry strip
- Primary content:
  - idle / listening / TX status
  - active or listening channel
  - Rio state badge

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

## Flight Operations

### Launch Readiness

- Purpose: interactive go/no-go checklist before entering a mission or headset
- UI type: readiness checklist
- Primary sections:
  - summary banner
  - Core API
  - DCS-BIOS
  - VAICOM
  - Rio
  - Audio Capture
  - Audio Level
  - PTT Bindings
  - Audio Drops
  - process health entries
  - VR compositor and overlay renderer health
- Data consumed:
  - unified state status block
  - process status
  - PTT state
  - audio health
  - VR health
- Primary actions:
  - route to telemetry
  - route to settings/audio
  - route to settings/PTT
  - microphone test flow
- Derived states:
  - waiting for data
  - all systems go
  - one or more issues detected
  - capture active but zero signal
  - VR liveness unavailable

### System Health

- Purpose: passive subsystem audit and pre-flight review
- UI type: status board
- Primary sections:
  - pre-flight checklist summary
  - detailed system checks list
- Data consumed:
  - same core health families as Launch Readiness without the same emphasis on inline navigation
- Derived states:
  - all green
  - degraded subsystem list
  - unavailable VR liveness telemetry

### Dashboard

- Purpose: mission-state and service-state overview
- UI type: operations dashboard
- Primary sections:
  - system status
  - services
- Data consumed:
  - unified state snapshot
  - source connectivity status
  - process status
- Primary content:
  - DCS, Core, VAICOM, Rio state
  - phase, airspeed, altitude, power state, weight on wheels
  - Core service metadata
  - Rio start/stop controls
- Derived states:
  - unknown when upstream data is unavailable
  - service failure with explicit reason text

### Voice HUD

- Purpose: real-time speech interaction feedback during operation
- UI type: live voice console
- Primary sections:
  - PTT status
  - live transcript
  - last recognition
  - last fallback
  - ambiguous recipient warning
  - recognition history
- Data consumed:
  - PTT session event state
  - recognition partial text
  - UX events
- Source and transport:
  - `recognition-partial` event channel
  - `ptt-session` event channel
  - `ux-event` event channel
- Derived states:
  - idle
  - transmitting
  - listening with partials
  - no intent matched
  - fallback engaged
  - ambiguous recipient detected

### Comms & Transcript

- Purpose: transcript stream and Rio conversational status
- UI type: message feed
- Primary sections:
  - Rio status strip
  - transcript log
  - optional dev PTT controls
- Data consumed:
  - transcript event stream
  - Rio status
  - dev PTT override state
  - PTT slot metadata for dev controls
- Derived states:
  - empty log
  - Rio disconnected
  - listening / processing / responding status
  - dev controls hidden or visible

### Radio Panel

- Purpose: live radio and recipient context for the mission
- UI type: mission/radio dashboard
- Primary sections:
  - mission information
  - radio cards
  - contact roster
- Data consumed:
  - `unifiedState.comms`
- Derived states:
  - no radio data available
  - partial radio information with nullable frequencies or modulation
  - dense contact roster grouped by category

### Action Feed

- Purpose: show tool execution lifecycle in a compact trace-oriented feed
- UI type: event feed
- Primary content:
  - dispatched, completed, blocked events
  - intent id
  - trace id
  - duration
  - blocked reason
- Data consumed:
  - `ux-event` stream, specifically tool lifecycle events
- Derived states:
  - in progress
  - completed
  - blocked
  - bounded ring-buffer history

### Session Timeline

- Purpose: unified event timeline across voice, comms, actions, and system signals
- UI type: searchable timeline
- Primary sections:
  - sticky PTT banner
  - toolbar with search and export
  - category filter chips
  - timeline event list
  - historical pagination
  - jump-to-latest affordance
- Data consumed:
  - live UX events
  - transcript/log messages
  - historical session events from command API
  - dev PTT state
- Derived states:
  - no results
  - filtered results
  - historical load error
  - auto-scroll disabled while user is inspecting older content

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

## Configurations

### General Settings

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

### Audio Devices

- Purpose: configure capture/output hardware and per-lane volumes
- UI type: device control panel
- Primary sections:
  - input device and level
  - output device and sample playback
  - Rio/SFX/System volume lanes
  - capture status
  - start/stop capture
- Data consumed:
  - device enumeration from startup commands
  - current audio health
  - stored settings
- Derived states:
  - capture running vs stopped
  - sample playback error
  - live RMS visualization while capture is active

### Push-To-Talk Bindings

- Purpose: manage aircraft-specific TX slot bindings
- UI type: binding matrix
- Primary sections:
  - aircraft selector
  - listening-for-input banner
  - TX slot rows with action buttons
- Data consumed:
  - aircraft list
  - aircraft TX slot definitions
  - current PTT bindings
  - binding-captured events
- Derived states:
  - listening for binding capture
  - no binding
  - active TX indicator
  - clear or bind action available

### VR Overlay Settings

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

## Debug And Observability

### Telemetry

- Purpose: inspect runtime state and source connectivity in a utilitarian surface
- UI type: inspector
- Primary sections:
  - connection summary
  - raw state actions
- Data consumed:
  - unified state snapshot
  - Core connectivity status
- Primary actions:
  - open state viewer modal
  - copy snapshot JSON
- Derived states:
  - Core disconnected placeholder
  - copy confirmation

### State Viewer Modal

- Purpose: deep inspection of the current Core snapshot
- UI type: modal inspector
- Primary behavior:
  - opens from Telemetry
  - groups top-level sections
  - supports expand/collapse
  - closes via close button or Escape

### Global Reconnect, Toast, and Error Surfaces

- Purpose: make non-steady-state behavior visible across the app
- UI type: shell and transient feedback
- Required behaviors:
  - reconnecting is visible and actionable
  - recoverable errors may be localized to a single view
  - save/failure/success notifications are visible without moving the user away from current context

## Testing And Developer Tools

### Intent Testing

- Purpose: validate recognition and intent mapping without normal flight flow
- UI type: test workbench
- Primary sections:
  - recipient class selector
  - intent browser
  - recognition test controls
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

### Dev PTT Controls

- Purpose: let developers or testers simulate PTT without the full normal path
- UI type: developer-only control strip
- Current surfaces:
  - transcript view
  - session timeline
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
