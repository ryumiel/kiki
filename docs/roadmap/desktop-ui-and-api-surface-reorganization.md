# Desktop UI and API Surface Reorganization

> **Status:** Active follow-through
> **Affected areas:** `desktop/`, `crates/kiki-desktop/`, `crates/kiki-api/`, `crates/kiki-runtime/`, `contracts/`

## Transition to Rio clients

Frontend currently embeds the Integration settings editor in its observation
screen and client view. The immediate desktop delivery removes both entry
points and the Frontend route for opening a writable session and forwarding
settings actions. Direct commands, shortcuts and temporary changes must obey
the same boundary. Exercise a cockpit PTT binding through the command handler:
a Frontend request leaves the stored value and active binding intact.
Integration can change both with Frontend closed. Frontend retains its own
preferences and Rio conversation controls. This change works with the shipping
service and leaves navigation redesign and read-only observation for separate work.
[Frontend settings implementation](https://github.com/ryumiel/kiki/issues/531)

In the target UI, each app edits its own settings. Integration keeps cockpit
controls, local diagnostics and live telemetry. Frontend shows flight-status
answers from Rio and owns full conversation history, export and the offline
Phrasebook. Preserve affected behavior before retiring old destinations.
The owner of a control stays the same across Setup, Flying and Review. In
the layout below, cockpit PTT bindings, radio contacts, VR settings and the
raw telemetry inspector belong to Integration on the DCS PC. Frontend can
present the current Rio exchange and command outcomes without subscribing to
DCS telemetry. It keeps history, export and the offline Phrasebook.

The [Kiki Rio delivery sequence](kiki-rio.md) covers voice migration. The
broader three-mode layout has its own completion criteria.

## Goal

Reorganize the desktop UI from a data-category-driven layout into a pilot-workflow-driven layout
and finish retiring legacy compatibility surfaces that remain after the domain-scoped event/store
work.

## Why This Is A Roadmap Item

The current desktop surface grew organically alongside backend features. Each new data domain
received its own view, and the resulting launcher still does not match how a pilot actually uses
the system: setup -> fly -> review. The domain-scoped event and store foundations are now in place,
but the navigation model, composite pilot views, dev-mode gating, and legacy compatibility cleanup
still cut across the Tauri event model, frontend store layer, and component tree.

## Current Status

The domain-scoped signal model has shipped. Focused Tauri events, matching hydration commands,
`voice-session`, `action-outcome`, and the split Zustand stores are documented in
[../arch/ui-observability.md](../arch/ui-observability.md), [../../desktop/README.md](../../desktop/README.md),
and the module docs under `crates/`.

Remaining work:

- replace the current data-category sidebar with Setup, Flying, and Review modes
- combine voice status, radio context, callability, and transcript/action history into a Flying
  mode that works without tab switching
- combine launch readiness, system health, and essential settings into a single Setup flow
- keep raw telemetry, intent testing, simulation, and process diagnostics behind a dev-mode surface
- retire legacy `world-model-changed` and fragmented voice-event compatibility only after the
  default UI no longer depends on those paths

## Pilot-Visible Outcomes

When this roadmap item closes:

- the desktop app has three clear modes — Setup, Flying, and Review — that match the pilot's
  workflow rather than forcing navigation through data-category tabs
- the Setup mode gets a pilot from "app launched" to "ready to fly" in a single screen that
  combines readiness checks and essential settings, replacing the current three-view shuffle
  between Launch Readiness, System Health, and Settings
- the Flying mode shows voice status, radio context, callability, and transcript in one unified
  cockpit view so the pilot never needs to switch tabs during active play
- the Review mode provides a unified session timeline with merged event types and session
  statistics for post-flight debrief
- developer tools remain accessible but are gated behind a dev toggle rather than occupying
  first-class sidebar slots
- legacy compatibility events no longer define the default pilot-facing experience

## Technical Enablers

### Dev surface gating

Separate Tauri commands into three tiers without changing their implementation:

| Tier | Visibility | Examples |
|------|-----------|----------|
| Pilot | Always available | `get_connectivity`, `get_comms`, `start_audio_capture`, `set_ptt_binding` |
| Agent | HTTP API only (bearer auth) | `/v1/command`, `/v1/capabilities`, `/v1/stream` |
| Dev | Gated behind `KIKI_DEV` or app mode | `simulate_ptt`, `run_ptt_smoke`, `test_recognition_with_wav`, `log_frontend_error` |

Each desktop app hides its own dev-tier UI when not in dev mode. Commands themselves remain registered; the
gate is on the desktop view layer.

### Three-mode desktop layout

Replace the current 11-view sidebar with a mode switcher:

**Setup mode** — a single screen combining readiness checklist (source connectivity, audio health,
PTT bindings, VR status) with inline quick-settings (audio device, speaker, volume, PTT binding
editor, VR profile). Replaces current LaunchReadinessView, SystemHealthView, and the
settings-relevant portions of SettingsView.

**Flying mode** — a single composite view with four zones: Voice HUD (PTT timer, partial
transcript, last result), Radio Context (mission, player, radio list, recipients), Callability
(filtered "what can I say" with cooldown timers), and Transcript (merged voice commands, action
outcomes, and in-game radio in one scrolling timeline). Replaces current VoiceHudView,
RadioPanelView, CallabilityView, TranscriptView, and ActionFeedbackView.

**Review mode** — a unified session timeline merging all event types chronologically, with category
filters and summary statistics. Replaces current SessionTimelineView and the historical view of
ActionFeedbackView.

**Dev panel** — toggled via a gear icon or `KIKI_DEV`, containing the raw state viewer, intent
testing, dev PTT simulation, and process diagnostics. Absorbs current TelemetryView,
IntentTestingTab, DashboardView, and dev PTT controls from TranscriptView.

## Key Risks / Unknowns

- **Event splitting granularity.** If domain events fire too frequently or too rarely, some views
  may over-render or feel laggy as the composite views replace the current tabs.
- **Migration window.** Running legacy and focused event paths in parallel increases backend work
  during the transition. The duration of the overlap period should be bounded.
- **Flying mode layout density.** Combining five views into one composite screen risks information
  overload. The layout needs pilot-driven feedback to validate zone sizing and information
  hierarchy.
- **Review mode data volume.** Merging live ring-buffer events with persisted JSONL session events
  into one timeline may surface deduplication or ordering issues at scale.
- **Store split overhead.** The focused store layer adds subscription coordination across
  `connectionStore`, `connectivityStore`, and `flightStore`. The benefit must continue to outweigh
  the complexity for the component set we actually have.

## Dependencies

- [../arch/ui-observability.md](../arch/ui-observability.md) — current UI signal model
- [../../desktop/README.md](../../desktop/README.md) — current desktop frontend docs
- [../../contracts/unified-state.schema.json](../../contracts/unified-state.schema.json) — world
  model schema
- [../../contracts/ui-event-voice-session.schema.json](../../contracts/ui-event-voice-session.schema.json) — voice session event schema
- [../../contracts/ui-event-action-outcome.schema.json](../../contracts/ui-event-action-outcome.schema.json) — action outcome event schema
- [../../contracts/ui-event-ux.schema.json](../../contracts/ui-event-ux.schema.json) — system UX warning schema
- [../../contracts/stream-frame.schema.json](../../contracts/stream-frame.schema.json) — streaming
  frame schema
- [../../contracts/overlay-payload.schema.json](../../contracts/overlay-payload.schema.json) —
  overlay payload schema
- [vr-native-operator-experience.md](vr-native-operator-experience.md) — completed; first-run
  onboarding scope absorbed by the Setup mode in this item
- [README.md](README.md) — delivery sequencing and milestone ordering for this item
  relative to other roadmap items

## Exit Criteria

- the desktop frontend has a mode switcher (Setup, Flying, Review) instead of an 11-item sidebar
- Setup mode combines readiness checks and essential settings in a single flow
- Flying mode shows voice HUD, radio context, callability, and transcript without tab switching
- dev-only views and commands are gated behind dev mode and do not appear in the default navigation
- legacy state and voice-event compatibility paths are no longer the primary desktop transport
- `ui-observability.md` and `desktop/README.md` are updated to reflect the final layout and any
  compatibility paths that remain intentionally supported

## Non-Goals

- changing the HTTP/SSE API surface (`/v1/state`, `/v1/stream`, etc.) — that surface serves
  external consumers and is already well-structured
- changing the VR overlay shared-memory pipeline or overlay payload schema
- redesigning the contract schema layer — the current schemas are sound
- adding new telemetry fields or expanding DCS data coverage
- designing the full first-run onboarding wizard beyond what the Setup mode's integrated
  readiness-and-settings screen provides
- changing the WebSocket IPC between Core and Rio

## Application separation and scope

The [application-role decision](../adr/application-roles-and-local-administration.md)
and [state handoff](../ipc/integration-admin.md) establish a separate transition:
common Frontend/settings and portable two-process behavior on macOS, then actual
Windows Integration, then final Windows/Apple verification. Completing common
preparation does not establish native platform behavior; each stage is accepted
before the next starts. Original shell work can start independently of detailed
adapter implementation.

Application separation does not include or complete this item's Setup/Flying/Review
composition, dev gating or compatibility retirement. Keep those outcomes and
estimates separate. Re-estimate the transition after auditing native mutation
coverage and bridge scope; do not absorb this full redesign into its estimate.
The approved baseline defines contracts only; each implementation updates current
architecture/navigation when its behavior lands.

## Phased Delivery

This work can be delivered incrementally without breaking the existing UI at any step.

**Phase 1 — Mode-based layout.** Implement the three-mode navigation and composite views. Start
with Flying mode (highest pilot impact), then Setup, then Review.

**Phase 2 — Dev-mode gating.** Move raw state inspection, intent testing, simulation, and process
diagnostics behind the dev surface.

**Phase 3 — Deprecation cleanup.** Remove `world-model-changed` as the primary desktop transport.
Remove deprecated event channels and unused compatibility commands once no default UI path depends
on them. Update owning docs.

## Closeout Rule

When complete, move the durable results into
[../arch/ui-observability.md](../arch/ui-observability.md) (updated signal and event model),
[../../desktop/README.md](../../desktop/README.md) (updated view layout and store architecture),
and module docs under `crates/kiki-desktop/src/` (updated command and event wiring). Then reduce
this file to reflect any remaining follow-up or delete it entirely.
