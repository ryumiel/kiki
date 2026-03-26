# VR UI Spec

> Status: active spec
> Scope: in-headset UI widgets, placement model, prioritization, and desktop-config relationship

This document specifies the intended VR-facing UI for Kiki. It covers the actual pilot-facing overlay widgets plus the placement and suppression rules that control how they appear in headset.

## VR UI Boundaries

VR UI is not a full application shell. It is a constrained runtime HUD surface intended to support the pilot while hands and eyes are already occupied.

VR UI should therefore prefer:

- low-latency visual confirmation
- concise content
- limited simultaneous density
- predictable placement
- strong distinction between transient and persistent information

The current VR UI model centers on three main runtime widgets plus warning treatment:

1. subtitle
2. comms card
3. checklist
4. warning/critical styling path

## Runtime Widget Types

### Subtitle

- Purpose: show short speech and system feedback during active interaction
- UI type: transient caption strip
- Payload fields:
  - `version`
  - `kind = subtitle`
  - `text`
  - `severity` optional, one of `info`, `warning`, `error`
  - `traceId` optional
- Default placement behavior:
  - anchored at `bottom-center`
  - stack size 1
  - auto-dismiss after 5000 ms by default
- Consumption notes:
  - runtime renders severity as a styling concern
  - desktop preview should show the same placement semantics as live VR when possible
- Example intent:
  - recognition confirmation
  - fallback reason
  - short system message

### Comms Card

- Purpose: show command routing and execution outcome in a structured card
- UI type: compact action-result card
- Payload fields:
  - `version`
  - `kind = comms_card`
  - `recipient`
  - `intent`
  - `status = executed | blocked`
  - `correctedLine` optional
  - `blockedReason` optional
  - `suggestions` optional
  - `traceId` optional
- Default placement behavior:
  - anchored at `bottom-left`
  - stack size 2
  - auto-dismiss after 8000 ms by default
- Consumption notes:
  - blocked results should be visually distinct from executed results
  - correctedLine is secondary detail, not the headline
  - suggestions are contract-supported even if a minimal renderer does not show all of them

### Checklist

- Purpose: show procedural progress and the next action to take
- UI type: procedural panel
- Payload fields:
  - `version`
  - `kind = checklist`
  - `title`
  - `status = active | completed | aborted`
  - `currentStep`
  - `nextStep` optional
  - `traceId` optional
- Default placement behavior:
  - anchored at `middle-right`
  - stack size 1
  - dismiss timeout 0, meaning sticky/persistent until superseded or explicitly cleared
- Consumption notes:
  - checklist is intentionally longer-lived than subtitle or comms card
  - completed or aborted states should remain semantically obvious

### Warning Treatment

- Purpose: visually elevate urgent feedback over normal informational overlays
- UI type: high-salience alert style
- Current relationship to the model:
  - warning is represented today as styling/priority treatment rather than a separate top-level overlay payload contract
  - severity on subtitle and warning-priority handling in runtime should make critical items survive suppression rules where normal informational overlays do not

## Placement Model

### Anchor Grid

VR widgets are conceptually arranged on a 3x3 anchor grid:

- top-left
- top-center
- top-right
- middle-left
- center
- middle-right
- bottom-left
- bottom-center
- bottom-right

Desktop VR settings expose these anchors directly.

### Cylindrical Layout

VR widgets are placed on a virtual cylinder rather than a flat screen. Important placement parameters include:

- `safe_zone_deg`
- `cylinder_radius_m`
- `cylinder_vertical_offset_m`
- widget-specific `width_m`
- widget-specific `depth_m`
- widget-specific `slice_count`

The shared-memory layout contract publishes coherent atlas plus layout snapshots, and consumers treat the placement as cylindrical.

### Stacking

Widgets stack within their assigned zone up to `max_stack`. This matters most for:

- subtitle: typically 1
- comms card: typically 2
- checklist: typically 1

Stack limits are part of usability. They prevent the HUD from becoming unreadable during high event rates.

## Prioritization And Suppression

### Do Not Disturb Phases

VR settings support `dnd_phases` so non-warning overlays can be suppressed and queued during selected flight phases.

Current defaults include:

- Approach
- Landing

Expected behavior:

- non-warning overlays may be suppressed during active DND phases
- warning/critical content should bypass normal suppression rules
- queued content may be replayed when the phase exits, subject to runtime policy

### Dismiss Behavior

Widget dismissal semantics differ by widget type:

- subtitle: short-lived
- comms card: medium-lived
- checklist: sticky until replaced or explicitly cleared

The UI spec should preserve these differences because they encode workload assumptions.

## Accessibility

VR settings include an accessibility block and style overrides. Important supported concerns are:

- font size presets
- shape-coding toggles
- theme presets
- explicit style overrides for widget font sizes and colors

Design expectations:

- accessibility changes should preserve placement semantics
- color must not be the only carrier of urgency when shape coding is enabled

## Relationship To Desktop Configuration

Desktop is the authoring/configuration surface for VR UI. The VR settings editor on desktop is expected to expose:

- built-in profiles
- live preview controls
- geometry settings
- anchor-grid editing
- per-widget settings
- DND phase selection
- earcon controls
- accessibility options

That editor is not itself the VR UI. It is the configuration and preview surface for VR UI.

## Desktop Preview Relationship

The shared-memory protocol supports both live OpenXR consumption and desktop preview consumption. Preview should represent:

- the same widget types
- the same layout model
- the same profile and geometry semantics

Preview does not change the logical meaning of the HUD; it only changes the consumer.

## Canonical References

- `../../arch/vr-system.md`
- `../../ipc/vr-overlay-shmem.md`
- `../../../contracts/overlay-payload.schema.json`
- `../../../contracts/vr-overlay-shmem.schema.json`
- `../../../desktop/src/components/settings/VrOverlaySettings.tsx`
- `../../../desktop/src/components/overlay/Subtitle.tsx`
- `../../../desktop/src/components/overlay/CommCard.tsx`
- `../../../desktop/src/components/overlay/Checklist.tsx`
- `../../../desktop/src/components/overlay/Warning.tsx`
