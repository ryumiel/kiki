# Designer Handoff

> Status: active handoff note
> Audience: independent UI and UX designers who are not expected to read the codebase
> Scope: visual baseline, glossary, non-negotiable constraints, allowed design freedom, and expected mockup outputs

This document is the entry point to use when sending the UI spec package to an external designer.

Note: the specs in this package describe the **target** desktop UI design (Operations Console with tab bar navigation and Mission Feed). The current shipped implementation uses an older sidebar layout. The migration is tracked in `desktop-ui-reorg-plan.md`. Designers should design to the target spec, not the current implementation.

If you send the UI docs outside the engineering team, send this file together with:

- `README.md`
- `desktop-ui.md`
- `vr-ui.md`
- `ui-data-models.md`
- `ui-example-payloads.md`
- `ui-state-matrix.md`

The rest of the repo is not required to understand the product surface well enough to design mockups.

## 1. What Kiki Is

Kiki is a voice-first companion system for DCS World with two UI entry points:

1. a desktop launcher and control surface
2. an in-headset VR overlay

The desktop UI is where the user configures devices, checks readiness, monitors the system, and accesses debug or developer tooling.

The VR UI is where the pilot receives concise, low-latency feedback while already inside the cockpit.

## 2. What The Designer Is Expected To Design

The current design task is mockup design, not implementation. The expected deliverables are static or lightly annotated UI mockups for:

1. shared desktop shell (tab bar, header, footer, split pane)
2. Mission Feed view (primary — AWACS Console two-zone layout)
3. Preflight Check view (primary)
4. Settings view with sub-tabs (primary)
5. Auxiliary panels: Radio, Callability, Telemetry, Intent Lab
6. VR in-headset widget compositions
7. key loading, empty, degraded, and error states

Do not design new product flows that are not described in this spec set unless clearly marked as a proposal.

## 3. Platform Assumptions

### Desktop

- current product surface is a native desktop app shell
- mockups should be optimized for desktop-first use, not mobile
- do not produce mobile or tablet variants unless explicitly requested
- current layout model is a fixed app shell with:
  - header row: 60 px
  - tab bar: 40 px (replaces left sidebar)
  - footer row: 40 px
  - primary content area: remaining width and height
  - optional auxiliary panel: resizable right split pane (~35-40% of content width when open)
- there is no left sidebar; top-level navigation uses the tab bar
- many content views intentionally use a centered reading column with `max-width: 800px`

### VR

- current product surface is an in-headset overlay, not a full immersive app shell
- the UI should feel lightweight, legible, and low-latency
- visual density must remain lower than desktop density
- responsive behavior below the desktop shell baseline is currently out of scope for mockup design

## 4. Product Glossary

Use these definitions in mockup annotations and design discussions.

### Rio

The conversational or agent-side service that handles richer voice interaction and responses. In desktop UI it appears as a status source and a managed service.

### VAICOM

An integration source related to DCS radio and communications state. In UI it appears primarily as a subsystem health source and connectivity signal.

### DCS-BIOS

An integration source for cockpit and aircraft telemetry. In UI it appears as a core runtime and telemetry dependency.

### PTT

Push-to-talk. This is the user action that opens a speech input session on a selected radio channel.

### Recipient Class

A category of target for a spoken command, for example ATC, flight, tanker, or a similar communications target class.

### Intent ID

The normalized internal identifier for a matched action, such as a comms action. This is acceptable in debug or testing UI and sometimes appears in observability views.

### Trace ID

A correlation identifier used to connect recognition, action dispatch, and completion or blocking. It is mainly useful in debug and observability surfaces.

### Fallback

The path taken when recognition succeeds enough to classify the situation but not enough to match a deterministic intent or action.

### DND Phases

Do Not Disturb phases for the VR overlay. During these phases, non-warning overlays may be suppressed to reduce cockpit clutter.

## 5. Current Visual Baseline

The designer is free to improve the visual language, but the current implementation already has a baseline style and sizing model.

### Desktop Baseline Tokens

Current color tokens:

- background primary: `#1a1a2e`
- background secondary: `#2a2a4e`
- background tertiary: `#16213e`
- text primary: `#e9e9e9`
- text secondary: `#b0b0c0`
- accent: `#4dabf7`
- accent hover: `#3b8cc7`
- success: `#4cd964`
- warning: `#ffcc00`
- error: `#ff3b30`
- pilot speech accent: `#4dabf7`
- kiki speech accent: `#4cd964`
- radio traffic accent: `#e8a838`
- system event accent: `#8b8ba0`

Current typography baseline:

- body font: `Inter`, with common system fallbacks
- monospace usage in debug and config areas: `Fira Code`
- header title size: about `1.5rem`
- panel title size: about `1.25rem`

Current spacing baseline:

- small: `8px`
- medium: `16px`
- large: `24px`
- border radius baseline: `8px`

Current shell baseline:

- top header uses tertiary background
- tab bar uses tertiary background and accent-colored active state
- centered content panels use secondary background and card-style padding

### VR Baseline Tokens

Current VR overlay styling uses:

- dark translucent backgrounds
- white text
- accent and status borders rather than large chrome
- subtitle at bottom center
- warning styling with orange or red emphasis
- quick entrance animation rather than heavy motion

Current VR baseline sizes:

- subtitle text around `18px`
- comms card label sizes around `11px` to `14px`
- warning banner around `24px`

These are baseline references, not final design limits.

## 6. Non-Negotiable Design Constraints

These constraints come from product behavior and runtime realities. Mockups should preserve them.

### Desktop Constraints

1. The desktop product is desktop-first and operationally dense. Avoid mobile-web patterns.
2. Shared shell is always visible: header, tab bar, and footer are persistent. The auxiliary panel is optional and togglable; it is not always visible.
3. Pre-flight views should feel actionable and high-confidence, not exploratory.
4. Debug and testing surfaces may be denser and more utilitarian than the polished operational views.
5. The UI must clearly distinguish:
   - waiting and loading
   - disconnected and unavailable
   - degraded but usable
   - healthy and ready
6. Operational views should not look like generic dashboards detached from mission context.
7. Trace IDs and intent IDs are acceptable in debug or observability surfaces, but they should not dominate primary operational UI.

### VR Constraints

1. VR is a HUD, not a full app shell.
2. Keep simultaneous visual density low.
3. Placement follows the defined 3x3 anchor grid and cylindrical model.
4. Widget persistence differs by widget type and must remain distinguishable:
   - subtitle: short-lived
   - comms card: medium-lived
   - checklist: persistent and sticky
5. Warning or critical feedback must be visually distinct from ordinary informational feedback.
6. DND phases may suppress non-warning overlays; designs must preserve this concept.
7. Accessibility options must not rely on color alone.

## 7A. Density, Readability, And Overflow Rules

These rules should be treated as mockup-level constraints, not implementation suggestions.

### Desktop Density

1. Operational views may be information-rich, but they should not require horizontal scrolling in the normal desktop shell.
2. Primary operational cards should preserve readable scan paths over extreme density.
3. Debug and testing views may be denser than operational views, but should still keep status, actions, and identifiers visually separable.
4. Tables, feeds, and lists should prioritize visible status, label, and one level of supporting detail before secondary metadata.

### VR Density

1. Design VR compositions as if the pilot can only comfortably process a small number of simultaneous visual objects.
2. A normal in-headset composition should assume one subtitle region, up to two stacked comms cards in one zone, and one checklist panel.
3. Do not design HUD compositions that imply many simultaneous widgets across all nine anchor zones.
4. The center anchor should remain visually conservative because it competes most directly with pilot attention.

### Text Wrapping And Truncation

1. Natural-language content should wrap before it truncates.
2. System identifiers may truncate before long natural-language instructions do.
3. Use these baseline rules: status pills and small badges stay single line; transcript and message bodies wrap; blocked reasons and fallback reasons wrap; intent IDs and trace IDs may truncate or visually de-emphasize; settings key descriptions may truncate in dense tables if the full value is recoverable elsewhere.
4. In VR mockups, treat subtitle as short text with ideally one line and at most two lines in a mockup, treat the comms card as a compact card with a short headline and limited supporting detail, and show only the current checklist step with an optional next step rather than a long checklist history.

### Representative Content Length Expectations

Use these expectations to size common components conservatively:

1. blocked reasons should fit within one to two wrapped lines in desktop and one compact wrapped block in VR
2. recipient names may be short or medium length, but should not dominate card width
3. intent IDs may be visually de-emphasized and truncated before natural-language copy is truncated
4. transcript lines and fallback reasons should prefer wrapping over truncation

### Accessibility Baseline

1. Desktop and VR mockups should target WCAG AA-style contrast discipline as a baseline.
2. Focus, selected, active, and disabled states should be visually distinct.
3. Warning and error states should not be distinguished by color alone.
4. When showing accessibility variants, include at least a larger text option, a stronger contrast option, and shape or icon reinforcement for warning and blocked states.

### Focus, Selection, And Disabled-State Treatment

Use these as baseline interaction requirements in mockups:

1. keyboard focus should be visible with a clear outer ring or strong boundary treatment
2. selected navigation, filter, or mode controls should be visually distinct from hover-only states
3. disabled controls should remain legible but clearly unavailable
4. active states should be visually stronger than hover states

### Motion And Timing Discipline

1. Motion should support meaning, not spectacle.
2. Subtitle motion should feel lighter than warning motion.
3. Warning motion should feel more urgent than normal card entrance motion.
4. Toasts are transient and should not feel modal.
5. Reconnect, blocked, and warning states should feel noticeable immediately without requiring large animation.

Current baseline timings from the implementation:

- subtitle entrance: about `200ms`
- comms card entrance: about `300ms`
- warning pulse cycle: about `500ms`, alternating emphasis

These values are baseline references. The designer may refine them, but relative urgency must be preserved.

### Loading And Empty-State Treatment

Use these baseline patterns when designing states:

1. full-screen or app-wide startup loading: centered loading message or equivalent simple loading treatment
2. panel-level loading: muted placeholder rows, skeleton blocks, or concise loading label within the panel
3. empty data state: calm explanatory copy, not error styling
4. disconnected state: explicit degraded/error styling, distinct from loading and empty
5. historical or secondary data load failure: inline error treatment that does not erase already-loaded data

## 8. Things The Designer May Freely Propose

These are open for design exploration as long as product behavior remains intact.

1. desktop color refinement and tonal balance
2. typography improvements
3. card, list, and table visual language
4. iconography
5. nav styling and emphasis treatment
6. empty state illustrations or quiet placeholder treatments
7. modal and toast visual polish
8. animation and micro-motion suggestions
9. better grouping or visual hierarchy inside dense views
10. alternate styling directions for built-in VR themes

## 9. Things The Designer Should Not Invent Without Flagging Them As Proposals

1. new product flows not described in the specs
2. new VR widget types beyond subtitle, comms card, checklist, and warning treatment
3. mobile-specific IA
4. major reductions in visibility of readiness, health, or blocked-state feedback
5. removal of debug or testing surfaces from the package
6. changes that hide DND, cooldown, or blocked-reason semantics
7. changes that erase the distinction between desktop operational UI and VR runtime UI

## 10. Current Component And Layout Constraints

### Desktop Shell

- app shell is a grid with persistent header row (60 px), top tab bar (40 px), primary content area, and footer row (40 px)
- there is no left sidebar; top-level navigation uses the tab bar
- the primary content area fills all remaining width and height and scrolls vertically
- an optional auxiliary panel opens as a resizable right split pane (~35-40% of content width)
- design sub-desktop responsive variants only if explicitly requested later

### Primary Views And Auxiliary Panels

- the desktop surface has 3 primary views: Mission Feed, Preflight Check, and Settings
- primary views fill the entire content area below the tab bar
- 4 auxiliary panels (Radio, Callability, Telemetry, Intent Lab) open beside the active primary view in the right split pane
- auxiliary panels are togglable and do not replace the primary view
- most views are composed of stacked cards or panels
- panel baseline uses card treatment with medium-to-large padding
- status grids commonly use cards or rows with 200 px minimum column widths

### Mission Feed Layout

- uses a two-zone AWACS Console layout: conversation feed (left ~65%) + event gutter (right ~35%)
- conversation feed shows: pilot speech (blue, `#4dabf7`), Kiki responses (green, `#4cd964`), DCS radio traffic (amber gold, `#e8a838`)
- event gutter shows: tool dispatches, system events, warnings in compact monospace format
- gutter auto-collapses when the auxiliary panel opens
- conversation exchanges auto-group by traceId
- filter chips for category and severity

### Toasts

- bottom-right fixed stack
- maximum visible toasts: 5
- default durations:
  - info: 3000 ms
  - success: 3000 ms
  - warning: 5000 ms
  - error: 8000 ms
- toasts may queue if all visible slots are occupied
- treat the stack as viewport-anchored utility feedback in the lower-right corner, visually clear of the footer band

### State Viewer Modal

- centered modal over dimmed backdrop
- max width baseline: 900 px
- max height baseline: 80 vh
- grouped expandable sections

### Error Boundaries

- view-local error boundaries are inline panels
- fatal root-level error is a centered full-screen fallback

### VR Overlay Motion Baseline

- subtitle uses a quick fade-in style
- comms cards use a quick slide-in style
- warning banners use a pulsing emphasis treatment

The designer may refine these, but should preserve the relative meaning:

- subtitle motion should feel lighter than warning motion
- comms card entrance should suggest arrival of a new actionable event

### Representative Blocked Reasons

Designers do not need the full internal rule engine, but the UI should gracefully accommodate at least these blocked-reason families:

- `INTENT_UNKNOWN`
- `RADIO_NOT_ACTIVE`
- `RADIO_NOT_TUNED`
- `FREQ_NO_RECIPIENT`
- `RECIPIENT_NOT_AVAILABLE`
- `RECIPIENT_MISMATCH`
- `WRONG_INPUT`
- `GROUND_ONLY`
- `COOLDOWN_ACTIVE`
- `KILL_SWITCH_ENABLED`
- `NOT_IMPLEMENTED`

Treat blocked reasons as short technical-to-human explanations. Layouts should allow them to wrap without breaking card structure.

## 11. Mockup Priorities

If time is limited, design these first:

1. shared desktop shell (new tab bar + split pane model)
2. Mission Feed (two-zone: conversation feed + event gutter)
3. Preflight Check
4. Settings (3 sub-tabs: General, Audio & PTT, VR Overlay)
5. Radio auxiliary panel
6. in-headset VR overlay composition

Then expand to:

1. Callability auxiliary panel
2. Telemetry auxiliary panel (with service controls)
3. Intent Lab auxiliary panel

## 12. Required Mockup State Coverage

At minimum, include examples of:

1. healthy steady state
2. loading or waiting state
3. disconnected state
4. reconnecting state
5. blocked action state
6. no-match or fallback state
7. ambiguous recipient state
8. audio no-signal state
9. binding capture or listening state
10. VR warning override state
11. VR DND suppression concept
12. Mission Feed with active conversation exchange (pilot → Kiki → tool execution)
13. Mission Feed with event gutter visible
14. Mission Feed with auxiliary panel open (gutter collapsed)
15. Mission Feed with radio traffic entries

## 13. Questions The Designer Does Not Need To Ask Before Starting

These are already fixed enough in the package:

1. whether desktop and VR should be treated as separate entries
2. whether config, debug, and testing are part of desktop UI
3. whether example payloads are available
4. whether state behavior matters as much as screen layout

## 14. Questions That Are Still Legitimate Design Questions

These are acceptable areas for designer proposals:

1. how strong the visual separation should be between operations and debug surfaces
2. how branded vs utilitarian the desktop shell should feel
3. how much skeuomorphism or simulation flavor the VR UI should borrow from cockpit aesthetics
4. how to make dense screens legible without hiding important state
5. what iconography system best fits the product

## 15. Reading Order For External Designers

Recommended reading order:

1. this file
2. `README.md`
3. `desktop-ui.md`
4. `vr-ui.md`
5. `ui-example-payloads.md`
6. `ui-state-matrix.md`
7. `ui-data-models.md`

## 16. Canonical References Inside This Package

- `README.md`
- `desktop-ui.md`
- `vr-ui.md`
- `ui-data-models.md`
- `ui-example-payloads.md`
- `ui-state-matrix.md`
