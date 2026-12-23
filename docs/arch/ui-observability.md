# UI Observability and Pilot Feedback

## Overview

Kiki exposes pilot-facing feedback through three coordinated surfaces:

- the desktop launcher in `desktop/`
- the VR overlay pipeline documented in [../ipc/vr-overlay-shmem.md](../ipc/vr-overlay-shmem.md)
- external debugging and tooling surfaces on the HTTP/SSE API

This document is the owning cross-module note for the signal model behind those surfaces. It
describes what the UI consumes, how signals are grouped, and which contracts and transports are
canonical. Module-local UI behavior stays in [../../desktop/README.md](../../desktop/README.md),
while lower-level runtime details stay in [audio-and-ptt.md](audio-and-ptt.md),
[vr-system.md](vr-system.md), and the module docs under `crates/`.

## Pilot-Facing Surfaces

The current launcher and VR feedback model centers on these user-facing surfaces:

- **Launch Readiness / System Health**: pre-flight confirmation that telemetry, audio, agent, and
  VR surfaces are healthy before the pilot enters the headset.
- **Voice HUD**: live PTT state, recognition partials, final recognition results, and fallback
  status.
- **Radio Panel and transcript stream**: current radio state, recipients, and comms history.
- **Action Feedback and Session Timeline**: end-to-end correlation from recognition to dispatch,
  completion, blocking, and related historical events.
- **Callability**: which intents are currently callable, blocked, or cooling down.

The current desktop view layout and ownership boundaries are documented in
[../../desktop/README.md](../../desktop/README.md).

Settings microphone levels are private lease results from the selected
Integration input, independent of ordinary flight audio health. Windows
Integration Settings renders the selector, test status and RMS/peak meter through
the scoped local settings adapter.
The [temporary-resource protocol](../ipc/integration-admin.md#temporary-resources-and-lifecycle)
owns measurement bounds and retirement.

Launch Readiness's microphone entry only navigates to the scoped Settings action;
it issues no ordinary capture start/stop commands. Starting the test requires an
explicit input selection and Start in Settings. Readiness audio health continues
to describe ordinary flight capture, independently of the private test levels.

## State Ownership Model

### Runtime settings presentation boundary

The settings feature's passive
[RuntimeSettingsView](../../desktop/src/components/settings/RuntimeSettingsView.tsx)
renders the runtime-settings form and configuration outcomes for Integration
and a separate local preview. ResourceEditor in
[SettingsModule](../../desktop/src/components/settings/SettingsModule.tsx)
retains reads, drafts, saves, expected revisions, request generations, adapter
identity and late-reply guards. The controller injects temporary native-action
content; the passive view imports no transport or native-action modules.
The shared passive AircraftPttView and Audio/PTT fields accept draft values and
callbacks only. Discovery supplies authoritative saved names separately from
temporary opaque selections, while ResourceEditor retains raw invalid input and
the single complete resource save. Intended interaction and recovery behavior
is specified in [desktop UI workflows](../specs/desktop-ui-workflows.md).

Static scenarios import the view directly. Actual controller behavior is checked
separately through the existing SettingsOperations boundary with scripted replies.
Scenario changes reset only scenario-owned state. The preview's host-styled
wrappers establish shared content rendering, not attachment or lifecycle proof.
Production graphs and ordinary URLs exclude the preview and its fake transport.
See [preview usage and verification](../../desktop/README.md#runtime-settings-presentation-preview)
for the entry, reset convention, isolation checks and evidence limits.

The separate actual-host entry in that tooling loads the production App and
ClientView only after installing explicitly scripted native IPC and event
substitutes. It uses the real Ionic modal and CSS, the Integration Settings tab,
and the Windows fixed Frontend's observation source selection. It exercises
Integration's settings session and Frontend's presentation retirement and target
changes. Conversation remains a Frontend surface. Its independent
resource and temporary-action fixtures extend the same strict controller fake.
Admission, operation outcome, revocation acknowledgement and cleanup remain
distinct observations. Browser evidence qualifies visible composition, focus,
scrolling and response fencing under those substitutes; it cannot establish
native window lifecycle, stream/device/PTT execution or native lease cleanup.
Native/adapter verification retains those responsibilities. The passive graph
still imports neither native bootstrap nor the actual-host transport.

### DCS observation presentation boundary

The connected [DcsObservationView](../../desktop/src/components/DcsObservationView.tsx)
retains observation activation, explicit retry and clipboard effects. Its passive
[DcsObservationScreen](../../desktop/src/components/DcsObservationScreen.tsx)
consumes accepted typed projections/history and emits retry and filtered-copy
intents. Tabs, search and categories stay local. Source, mission, subscription
fences and document attachment lifetime remain with the existing observation
owner across navigation and remount.

Status and diagnostics import separate passive radio and callability renderers.
The legacy flight-store and capability-polling wrappers reuse those renderers,
so the passive graph cannot initialize their connected paths. Typed DCS preview
scenarios share the settings preview's separate entry, reset/remount and
production-exclusion convention. Preview effects remain local. Actual connected
recovery and clipboard tests supply separate ownership evidence; static host
styling does not. See [DCS preview usage and verification](../../desktop/README.md#dcs-observation-presentation-preview).

### Native conversation presentation boundary

[ConversationView](../../desktop/src/components/ConversationView.tsx) renders
accepted conversation state, the shared transcript and styles, and dispatches
DOM intents. Its feature-local display projection is pure. The native
[ClientView host](../../desktop/src/components/ClientView.tsx) retains admission,
reservation identity, source fencing, cleanup and modal generations, and injects
effectful audio/settings content. Start can precede provider readiness; PTT
requires it. The existing document-owned observation survives module replacement;
Connect retains its existing view-remount lifetime without a new HMR guarantee.
Behavior remains owned by the [native voice specification](../specs/native-client-voice-session.md)
and [application roles](../specs/application-roles-and-lifecycle.md).

The [conversation preview and verification](../../desktop/README.md#conversation-presentation-preview)
keep passive scenarios separate from an actual-host harness with mocked IPC.
Reset disposes scenario state only. Graph and URL checks exclude preview and
mock transport from production. Browser proof covers presentation/intent, while
production composition and observation tests remain lifecycle migration oracles;
neither fake state nor browser success grants native effect authority.

### Common Frontend ownership

The approved [application-role decision](../adr/application-roles-and-local-administration.md)
assigns presentation and explicitly selected native sessions to Frontend, runtime
and runtime settings to Integration, and conversations/providers to Rio. Shared
Zustand stores project authoritative source state; independent app processes do
not share store memory. One subscription owner per source supplies all views.
The [state handoff](../ipc/integration-admin.md#state-handoff-and-recovery)
defines snapshot/event/command-return order and bounded recovery. On macOS, the Frontend can observe a selected local Integration through the
authenticated common client. The native bridge owns one observation attachment
per Frontend document. A separate Zustand projection supplies the DCS views
across navigation without attaching to the native conversation, Core or Rio.
The in-process runtime views still use the Tauri stores described below.

UI state is intentionally split by transport ownership, domain ownership, and local UI concerns:

| Category | Examples | Ownership |
|----------|----------|-----------|
| Connection lifecycle | Core connection status, heartbeat timeout, reconnect attempts, staged hydration | `useConnectionStore`, backed by typed Tauri commands and runtime events |
| Domain snapshots | source connectivity, process status, comms, flight context, PTT state | Focused stores hydrated from commands and then kept current by focused events |
| Raw compatibility state | full `UnifiedState` replacement snapshots | `useWorldStore`, for Telemetry/raw state inspection and temporary compatibility consumers |
| Session event streams | `voice-session`, `action-outcome`, warning `ux-event`, transcript updates, agent status | Runtime and desktop event emitters |
| Local UI state | active tab, drawers, modals, draft form state, copy feedback | Frontend-only state in React/stores |

This split matches the launcher store structure under `desktop/src/stores/`:

- `useConnectionStore` owns Core lifecycle, heartbeat/reconnect behavior, staged hydration, retry
  state, and the initial subscription wiring for runtime events.
- `useConnectivityStore` owns source connectivity and process status.
- `useFlightStore` owns comms, flight context, PTT state, and nullable audio health. Audio health can
  be seeded or updated from accepted raw `UnifiedState.audio` snapshots, then maintained by live
  `audio-health` events. It remains non-gating: it is not part of the required hydration tuple.
- `useSessionStore` owns live session events, transcript messages, Rio status, and PTT session
  correlation buffers.
- `useUiStore` owns frontend-only UI state such as active navigation, device selections, state
  viewer controls, copy feedback, and developer PTT overrides.
- `useToastStore` owns transient frontend notification messages and dismissal state.
- `useWorldStore` owns raw `UnifiedState` compatibility only. It stores full snapshots from
  `get_core_state` and `world-model-changed` for Telemetry/raw state inspection and the temporary
  Dashboard weight-on-wheels BIOS exception. It is not synthesized from domain stores and is not the
  pilot-facing lifecycle or domain owner.

### Frontend DCS feature map

| Runtime surface | Frontend view and operation | Integration controls and Windows verification |
| --- | --- | --- |
| Dashboard, launch readiness, header and source indicators | Status reads readiness, source health, flight phase and PTT through `dcs_observation`. Retry attaches to the selected target and hydrates again. | Start/Stop Rio, runtime restart and ordinary capture stay with the runtime host. |
| Radio Panel | Status reuses the mission, player, radio and contact presentation with projected comms data. | DCS radio and input hardware behavior remain Windows qualifications. |
| Comms, Voice HUD, Action Feedback and Session Timeline | Conversation and history displays bounded live transcript, voice and action entries. Captured radio uses the current ledger and `history` for retained coverage. Traced action history uses the current session log. History search matches intent, error message and trace ID by case-insensitive substring. A matching live action can replace a historical result. Category filters and export apply locally to the displayed results. | Developer PTT stays in the runtime host. Unavailable legacy recovery is tracked separately from [#277](https://github.com/ryumiel/kiki/issues/277). |
| Telemetry and System Health | Diagnostics displays process/audio status and bounded raw telemetry with inspect/copy controls. | Verify actual audio, devices and VR health on Windows. |
| Callability and Intent Testing | Diagnostics uses projected callability entries for class and text filtering. | Recognition by device or WAV and intent test execution stay in the runtime-host developer view. |
| Runtime, environment and aircraft settings | Integration Settings uses the local settings and application-state operations with revision checks. The Frontend's explicit target choice selects its read-only observation source. | Device list/test, binding capture, runtime application and qualified Windows binding go to [#527](https://github.com/ryumiel/kiki/issues/527). |
| Credentials and temporary settings actions | Settings uses status/replace/remove for the legacy runtime credential. Capability discovery gates temporary controls. Windows Integration reports the standalone renderer's acknowledgement in session-scoped VR preview status. | Provider credentials stay with Rio. Common admission, scoped status and discovery dispatch belong to [#591](https://github.com/ryumiel/kiki/issues/591). Audio discovery and the shared flight audio gate belong to [#592](https://github.com/ryumiel/kiki/issues/592). Native retirement and results belong to capture [#593](https://github.com/ryumiel/kiki/issues/593), playback [#594](https://github.com/ryumiel/kiki/issues/594), binding [#595](https://github.com/ryumiel/kiki/issues/595) and preview [#596](https://github.com/ryumiel/kiki/issues/596). |
| Integration audio devices | Windows Integration Settings shows the current native input and output inventories, default and availability. Refresh is a read-only scoped request. | Integration owns the endpoint inventory and audio admission. [Administration IPC](../ipc/integration-admin.md#temporary-resources-and-lifecycle) defines selection freshness. |

The Frontend reports stale or disconnected state and clears fields that no longer
have a current source. Navigation preserves the selected attachment. Only an
explicit Retry or target selection opens a fresh observation after failure.

## Transport Surfaces

### Tauri IPC

Tauri IPC is the primary production surface for the desktop launcher.

- Commands provide current snapshots and operator actions through the typed API wrappers under
  `desktop/src/core/`.
- Event channels provide live feedback without requiring the frontend to own backend state.
- `useConnectionStore` hydrates connection-scoped state with the existing snapshot commands:
  `get_core_state`, `get_connectivity`, `get_process_status`, `get_comms`, `get_flight_context`,
  and `get_ptt_state`.
- Focused events keep domain stores current after hydration: `connectivity-changed`,
  `process-status-changed`, `comms-changed`, `flight-context-changed`, and `ptt-state-changed`.
- Nullable audio health in `useFlightStore` can seed or update from accepted raw
  `UnifiedState.audio` snapshots, then stay current through live `audio-health` events. It does not
  gate Core connection readiness or hydration and there is no separate audio-health snapshot command
  in this model. Both UnifiedState and live events omit `rms_level` until the current capture
  stream has measured input. A reading of zero represents measured silence.
- Comms `roster_observed` records recipient-field presence in the current
  VAICOM source snapshot, including an explicit empty map. Missing flags from
  older producers are unknown. Mission or source replacement clears the flag;
  recipient routing still uses the existing roster data.
- `useWorldStore` accepts equal or higher raw revisions within a Core instance. A new
  `context.lifecycle.core_instance_id` starts its own revision sequence only after
  `get_core_state` confirms it. An unfamiliar `world-model-changed` event triggers a lookup
  even while heartbeats continue. During hydration the connection store keeps the highest
  buffered revision for each instance. Rejected raw updates cannot clear comms or seed audio.
  Legacy snapshots and events without an ID use revision ordering until the first confirmed
  ID. After that, unidentified input is ignored. Focused stores never reconstruct raw state.

Representative feedback/event channels include:

- `voice-session` for PTT begin/end, recognition partials/finals, fallback, and ambiguous-recipient events
- `action-outcome` for traced tool dispatch, blocking, and completion outcomes
- `ux-event` for warning/system feedback that still does not belong on the session streams, including `audio_backpressure` and `audio_capture_failed`
- `transcript-event`, `rio-status`, and `overlay-trigger` for existing transcript, Rio status, and
  desktop notification flows
- `world-model-changed` for full unified world-state replacement on any revision delta
- `connectivity-changed`, `comms-changed`, and `flight-context-changed` for focused domain
  updates, with payload wrappers defined in [desktop events](../../crates/kiki-desktop/src/events.rs)
- `process-status-changed`, `ptt-state-changed`, and `audio-health` for runtime status forwarded
  by [desktop wiring](../../crates/kiki-desktop/src/wiring.rs), using types from the
  [runtime event bus](../../crates/kiki-runtime/src/event_bus.rs)
- `ptt-binding-captured` and `core-heartbeat`, also emitted by desktop wiring; the captured-binding
  type is defined in the [runtime PTT handler](../../crates/kiki-runtime/src/ptt/handler.rs)
- `env-changed`, emitted by [environment configuration](../../crates/kiki-desktop/src/env_config.rs)
- `test-recognition-partial`, emitted by the
  [test-recognition commands](../../crates/kiki-desktop/src/commands/test_recognition.rs)

These focused channels let consumers subscribe without full-world churn. The linked types and
emission sites own their payloads; [ADR-020](../adr/contract-source-of-truth.md) explains
the type-authority policy.

These channels are fire-and-forget. A closed or backgrounded desktop window must not back-pressure
runtime execution.

### HTTP + SSE

The HTTP/SSE surface on port `7201` exists for external tooling and debugging, not as the primary
desktop UI transport.

- `GET /v1/state` exposes the unified snapshot surface.
- `GET /v1/stream` exposes streaming lanes for telemetry, state, event, and status updates.
- `GET /v1/transcripts` exposes transcript history.

The desktop launcher should not depend on SSE for its normal in-process feedback loop.

### VR Shared Memory

The VR overlay path is a separate visual feedback surface.

- Desktop/runtime code produces `OverlayPayload` updates.
- `kiki-vr` renders atlas/layout data and publishes it to shared memory.
- the OpenXR layer consumes that shared memory and injects HUD widgets into the DCS frame loop.

This path carries visual overlay widgets only. See [../ipc/vr-overlay-shmem.md](../ipc/vr-overlay-shmem.md)
and [vr-system.md](vr-system.md).

## Correlation Model

Voice HUD guidance follows retained voice-event order. A later final retires the active
ambiguity prompt, and guidance from an earlier session remains in history with its session
context. Action Feedback derives its display from retained Core events so reopening the view
does not change observation times. It attributes a recognition only when both records have
matching nonempty session and trace IDs and matching supplied intent IDs. Records without
that identity remain separate Core evidence, including recovered history and orphan terminal
events. A provider acknowledgement or transcript does not establish an action result.

The feed shows source observation times at whole-second precision. An interval is labeled
approximate and shown only between ordered, correlated observations in different seconds;
missing, conflicting, or same-second observations do not establish a duration. Trace IDs
remain available in the details.

## Live input and action feedback

### Current delivery paths

In [CoreRuntime tool dispatch](../../crates/kiki-runtime/src/runtime/tool_dispatch.rs),
`process_request_with_audience` queues dispatch history only with both a
session event coordinator and a trace ID. The same prerequisites apply to
the outcome. A successful response records admission for `Queued` and
completion otherwise. A rejection needs a reason to enter this history.
[Session events](../../crates/kiki-runtime/src/session_events.rs) flush in
order immediately for an uncorrelated request or on
[PTT release](../../crates/kiki-runtime/src/ptt/event_loop/release.rs) for a
voice correlation after the final recognition event. Closed admission,
stale context and simulation replay,
conflict or capacity returns bypass the normal dispatch and outcome queues.
The [DCS request handler](../../crates/kiki-runtime/src/runtime/ws_inbound.rs)
can also return a scope rejection on an authenticated attachment before
entering CoreRuntime. That response bypasses both queues and reaches the same live feedback path.

[Integration feedback](../../crates/kiki-runtime/src/live_feedback.rs)
publishes each fresh action card independently of history and audio.
Direct Core timer actions supply their own outcome and status. A relay
timer permit alone produces no card or cue. Explicit checklist operations
use a dedicated widget and take their sound from the response. Automatic
progress triggers a cue when the displayed step changes. A persistent
evidence mismatch warns once per step until it clears.

[Runtime wiring](../../crates/kiki-runtime/src/wiring.rs) attaches the
audio listener alongside input services. PTT publishes the selected
recognition text and severity. Neither the VR forwarder nor a dispatch
echo plays an action sound. A paired result can appear on the DCS host
while the input owner plays its cue elsewhere.

[Protected relay receipt](../../crates/kiki-runtime/src/ptt/event_loop/direct/protected.rs)
binds the local input role for the synchronous call only. Rio checks the
generation origin and epoch before selecting the Core in
[core_relay_service.go](../../kiki-rio/internal/voice/core_relay_service.go).
[Voice handoff](../../kiki-rio/internal/voice/voice_handoff.go) defers ownership
changes during generation. A negotiated role requires an admitted owner.
Without handoff support, local media admission establishes ownership.
An unresolved role or an observer stays silent.

The [desktop Frontend](../../crates/kiki-desktop/src/client_transport.rs)
checks the admitted operation and voice role on live outcomes. History and
snapshots only update the view. Its [device output](../../crates/kiki-desktop/src/native_media.rs)
keeps effects separate from Rio playback acknowledgements. Both desktop
clients apply the same [cue selection](../../crates/kiki-runtime/src/feedback_policy.rs)
to input edges and action results. The existing effects switch and volume
apply independently of VR visibility.

Run `cargo test -p kiki-runtime --lib live_feedback` and
`cargo test -p kiki-desktop --bin kiki-desktop live_feedback` on Windows.
These exercise recording sinks, the visual and recognition subscribers,
untraced calls, role changes and failed delivery. The full runtime suite
also checks trace ordering, simulation replay and checklist changes.

### Input ownership

PTT and Speech report input edges, recognition, ambiguity and errors. Rio
reports input approval, refusal, interruption and response progress. Only
Core establishes action admission, completion or rejection and its reason.
Rio approval alone leaves execution unconfirmed. Rio reply generation and
spoken playback retain their existing policies.

Follow the [live action feedback decision](../adr/live-action-feedback.md).
For each fresh DCS action, Integration handles the actual action response
once at the request return boundary, including early rejections. Select
the playback owner from the input session before any sound is triggered.
On the `ToolRequest` path, have the runtime pass the returned `ToolResponse`
and original request context directly to the owning client's feedback logic.
Use the explicit outcome because `executed` can also be true for admission.
For non-PTT actions that return an outcome directly, use that result at its
own return boundary. Treat a cached simulation reply as replay. Never feed a
PTT echo, card or session event back as another result. This works without
a collector or trace ID and requires no synthetic
history. Keep the [correlation model](#correlation-model) for retained events.
Two calls with the same intent and timestamp remain two calls.

The client handling the input chooses wording, severity, color, display
duration and sound. Integration handles DCS host input even without a
connected Frontend. In a [paired native DCS session](../ipc/remote-client.md#dcs-and-fallon-on-a-paired-rio-host),
Frontend owns input and playback. Core retains execution authority and
Integration can present DCS state silently. A Frontend observing the host
never takes over playback.

During an input-device handoff, a delayed result can sound on both devices
if the new owner has already admitted media on the same operation. The live
record identifies the operation but omits the original input owner. Handoff
does not wait for outstanding calls. This exception applies only to the
in-flight result. Passive observation, reconnection and history stay silent.
Published queries and relay refusals before Core execution stay silent too.

For one live `Executed` delivered to the input owner with display and audio
enabled, count actual result plays across all clients, excluding input tones.
The Integration desktop [Action Feed](../../desktop/src/components/views/ActionFeedbackView.tsx)
shows one completion when the traced completion event is retained. Without
a trace or collector, expect no synthetic entry. Opening or restoring the
feed never adds sound.

| Input and environment | Integration VR | Integration Action Feed | Frontend display | Plays by Integration / Frontend |
| --- | --- | --- | --- | --- |
| DCS host input, Integration alone | One card | One completion if retained | Absent | 1 / 0 |
| Frontend input without DCS | No card | No DCS entry | One local completion | 0 / 1 |
| Native Frontend input through paired DCS | One card for a published DCS result | One completion if retained | One local completion | 0 / 1 |
| DCS host input with Frontend observing | One card | One completion if retained | One completion if observed | 1 / 0 |
| Windows headless alone | One card | No window | Absent | 1 / 0 |
| Resume, reconnect or history read | No new card | Restore retained events | Restore available records with original times | 0 / 0 |

Frontend observation targets the selected desktop Integration. Test Windows
headless independently, without a Frontend or Settings window. Missing
observations never imply completion. If the input owner lacks a live
result, no client substitutes a success cue or replays one from history.
Any new delivery interface requires separate agreement. Turning off
display removes only that display. Muting effects leaves the display intact
and reduces actual plays to zero.

| Fact | Owning client's presentation | Plays with effects enabled |
| --- | --- | --- |
| Input starts / ends | Listening / processing | Existing start and end tones once each |
| Final recognition failure or ambiguous recipient | Failure or request to clarify recipient | One warning |
| Rio handoff in progress | Processing | No failure tone |
| Rio response delayed five seconds | Delay notice | One short wait tone |
| Rio delivery failed or processing uncertain | Distinct failure or uncertainty message | One common warning |
| `Queued` | Accepted for processing | Zero |
| `Executed` | Completed | One confirmation |
| `Blocked` | Rejected with reason when supplied | One rejection |

### Local radio handoff

When a local radio recognition session supplies a matching fallback request,
[Integration](../../crates/kiki-runtime/src/ptt/event_loop/direct/delivery.rs)
shows processing and suppresses the local no-match warning. Direct TX4 and
ordinary recognition failures retain their existing feedback. Each radio wait
has its own subtitle trace. The [VR bridge](../../crates/kiki-vr/src/vr_bridge.rs)
replaces that wait on failure and removes only that wait on completion or
supersession, including in a stack of sticky subtitles. The observing
Frontend never plays a second cue or restores sounds from history.

Each attempt uses monotonic time and the existing
[v4 voice exchange](../ipc/rio-voice-v4.md). The start reply admits input.
Five seconds without admission or five seconds without send progress after
admission stops outstanding sends. A queued end frame alone proves nothing
about delivery. Busy playback, withdrawn radio context, a confirmed rejection
or a disconnect before the end can reach Rio produces a delivery failure.
When the end may have reached Rio, loss of contact leaves processing
unconfirmed. Both messages use the same warning once. Neither retries.

The completed end write starts two clocks. After five seconds without audio
or a final response, Integration shows that processing continues and plays
one short wait tone if effects are enabled. Only the first matching
`output_active` reply restarts the 45-second silence limit. Expiry reports
uncertainty without cancelling Rio work. First audio or a matching silent
`response_completed` ends the wait and discards any pending wait tone.
If Rio retires the acknowledged DCS response before audio arrives, a
matching idle `context_changed` status ends the wait immediately and reports
uncertainty about processing. It does not determine the Core action result.
Valid audio ends the response wait even when local playback is unavailable
or buffered. Arrival alone never indicates playback or Core action completion.

### Migration checks

1. For [#1266](https://github.com/ryumiel/kiki/issues/1266), run real card
   and PTT subscribers together against a recording audio sink. Replace both
   result sound triggers with the owner's single decision. Keep existing
   visual publishers during this step. Check the sound counts in both tables
   and compare visible updates with the existing baseline. Record mixer plays
   and display updates separately. Repeat with display off and sound
   on, then sound off and display on. Check input edges, partial recognition
   (silent), final failure, ambiguity and timeout separately.
2. For DCS host input, run each outcome with and without a trace and with
   the collector detached.
   Include an early context rejection and a separate authenticated request
   rejected for scope before CoreRuntime. Neither executes the request.
   With both outputs enabled, expect zero Core cards and one rejection sound
   per early rejection in #1266. Keep admission checks intact.
   Close the connection before request admission and verify that no action
   runs and no result is invented. Separately, fail the send after local execution
   has produced a response. The active Integration still processes that
   response once. Rio treats the outcome as unknown and does not replay
   the action on reconnect. Expect one live decision per fresh response and
   two plays for two identical untraced completions in the same second.
   Verify traced dispatch precedes outcome and voice attribution survives
   restoration without replay. On desktop Integration, repeat with an observer
   disconnected and reattached. Compare the same action initiated by a paired native Frontend.
   Only the input owner plays the result. Reopen the Action Feed and verify
   the retained counts and silence in both cases. A dedicated checklist
   cue replaces the generic confirmation.
3. For [#1268](https://github.com/ryumiel/kiki/issues/1268), preserve the
   sound counts and check the target displays in both tables after moving
   visual publication. Each early rejection now yields one Integration
   rejection card with its reason and one rejection sound. Compare the
   [VR transition checks](vr-system.md#feedback-transition-checks) before
   and after the switch. Whichever change lands last with #1267 must also
   verify that the delay produces one subtitle and one wait tone.

## Canonical Contracts

Field-level schema ownership stays in `contracts/`:

- [../../contracts/ui-event-voice-session.schema.json](../../contracts/ui-event-voice-session.schema.json)
- [../../contracts/ui-event-action-outcome.schema.json](../../contracts/ui-event-action-outcome.schema.json)
- [../../contracts/ui-event-ux.schema.json](../../contracts/ui-event-ux.schema.json)
- [../../contracts/unified-state.schema.json](../../contracts/unified-state.schema.json)
- [../../contracts/stream-frame.schema.json](../../contracts/stream-frame.schema.json)
- [../../contracts/overlay-payload.schema.json](../../contracts/overlay-payload.schema.json)

Transport narratives that complement those contracts:

- [../ipc/core-rio.md](../ipc/core-rio.md)
- [../ipc/desktop-rio-audio.md](../ipc/desktop-rio-audio.md)
- [../ipc/vr-overlay-shmem.md](../ipc/vr-overlay-shmem.md)

## Related Owning Docs

- [../../desktop/README.md](../../desktop/README.md) — launcher surfaces and current UI model
- [audio-and-ptt.md](audio-and-ptt.md) — audio, PTT, and speech runtime behavior
- [vr-system.md](vr-system.md) — VR overlay runtime, preview flow, and shared-memory behavior
- [../../crates/kiki-desktop/src/README.md](../../crates/kiki-desktop/src/README.md) — desktop backend commands, event sink, and runtime wiring
