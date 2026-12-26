# Kiki Desktop

> **Status**: Independent macOS Rio client mode is shipped with offline actual-peer verification and a scoped physical journey using built-in devices and simulated Core. Broader qualification remains limited; see the [qualification record](../docs/specs/native-client-voice-session.md#qualification-record-2026-10-05).
> **Location**: `desktop/` (frontend), `crates/kiki-desktop/` (Tauri backend)
> **Framework**: Tauri 2.0 + React + TypeScript

Lightweight VR-ready native desktop application for Kiki. It handles audio capture, PTT detection, process orchestration, and DCS integration.

Start with [Quick Start](#quick-start) and [Testing](#testing).
The frontend starts in [main.tsx](src/main.tsx). See
[Architecture Boundaries](#architecture-boundaries) for the native backend
and shared runtime.

## Build the macOS app bundle

On macOS, install the [Rio Go toolchain](../kiki-rio/README.md#build-and-run),
materialize the [Vosk library and model](../docs/tools/vosk-macos-setup.md),
install the desktop dependencies with `npm --prefix desktop ci`, and run
`npm --prefix desktop run bundle:macos -- --bundles app` from the repository root.
The command uses Tauri's app bundler and its configured signing identity.
It includes the staged Vosk library and the Go Rio sidecar.
See the [speech architecture notes](../crates/kiki-speech/architecture.md)
for the Vosk paths used by development builds and the app bundle.

For Fallon Training on Apple Silicon, build and launch the
[standalone Go Rio Training distribution](../kiki-rio/README.md#fallon-training)
on the Rio host. It installs the native speech runtime with the foreground Rio
executable. For a same-Mac listener on port 7202, enroll the Frontend in the
protected profile and set **Rio Host** to `wss://127.0.0.1:7202/voice`. Select **Flight Training** from the protected General attachment before voice Start.

## Architecture Boundaries

- React frontend lives under `desktop/src/`.
- Tauri backend commands and desktop integration live under `crates/kiki-desktop/src/`.
- Shared runtime services for desktop and headless live under `crates/kiki-runtime/`.
- Desktop-to-Rio audio transport is documented in [docs/ipc/desktop-rio-audio.md](../docs/ipc/desktop-rio-audio.md).

## Recording a problem

Ask Rio to [record an observation](../docs/specs/feedback.md) during a
conversation. Frontend and Integration use the same Primary repository.
Action Feedback continues to show command results.


## Local Rio in Windows Integration

Use the window's **Integration** menu or the Integration tray icon menu. Select
**Start or reuse local Rio** or **Stop local Rio**. Put the [Rio CLI](../kiki-rio/README.md)
beside Integration or build it in the `kiki-rio/` directory of the same
development checkout. The menu manages the standalone deterministic service.
Cockpit voice attachment follows its own connection flow.

## Integration audio devices on Windows

Open Kiki Integration's **Audio & speech** settings and find **Integration
audio devices**. The input and output lists show Integration's current
devices, default and availability. After changing Windows audio devices, use
**Refresh audio devices** or **Refresh saved devices**. In both Integration
and Frontend, either button updates the lists and saved device options while
preserving unsaved edits. Microphone tests and sample playback have separate
selections and refresh controls. See
[Integration administration](../docs/ipc/integration-admin.md#temporary-resources-and-lifecycle)
for selection and admission behavior.

In Windows Integration, expand **Settings** in the sidebar. **Audio & speech** contains devices,
volume, microphone testing, sample playback and speech recognition. **Push-to-talk** contains
global and aircraft bindings. **AI provider** owns provider preferences and credentials.
Choose **DCS World** for folder detection, installation and Saved Games paths. **VR overlay**
contains widget enablement, placement, appearance, accessibility, sound cues and temporary
previews. Leaving this section retires its preview. **Services & startup** contains startup
preferences and the explicit runtime restart. Open **Advanced** there to edit environment overrides.

Switching sections preserves drafts. **Save shared settings** lists each pending field and its
section. Aircraft bindings, environment overrides, credentials and provider Apply save independently.
Open **AI provider** → **Conversation prompts** to edit
[shared General settings](../docs/getting-started.md#edit-general-settings)
and this installation's DCS prompts.

Under **Microphone test**, select an available **Test microphone**
and choose **Start microphone test**. Integration shows the selected input's
RMS/peak level and private operation/cleanup status. Use
**Stop microphone test** to end it; closing or hiding Settings also retires the
session. Refresh the microphone inputs after hotplug or a stale selection, then
select explicitly again. A flight-owned input reports in use and is not stopped
by the test. The test measures levels without recording or speech recognition.

When Core is connected and flight capture is inactive, **Open microphone test
in Settings** in Launch Readiness opens the Audio & speech section of the runtime's
Settings session. Select an available input and explicitly choose **Start
microphone test** there. Navigation leaves the microphone and ordinary flight
capture alone.

The ignored native test
`audio::discovery::tests::windows_native_retained_selections_reject_hotplug_without_retargeting`
checks retained output selections across physical removal and reconnection.
Set `KIKI_AUDIO_TEST_OUTPUT` to the exact Windows label and
`KIKI_AUDIO_TEST_SIGNALS` to a fresh absolute directory. Run the test with
`cargo test --locked -p kiki-runtime --lib windows_native_retained_selections -- --ignored --nocapture`.
After the test creates `ready`, disconnect that device and create `unplugged`
in the signal directory. After `removed-verified`, reconnect it and create
`reconnected`. The test checks unavailable and stale results before refreshed
selection, then confirms the restored exact endpoint. The operator wait is
bounded to five minutes per signal.

## iOS client

The same React/Ionic client view and Rust worker run in the iOS 26+ Tauri app.
The [mobile entry](../crates/kiki-desktop/src/lib.rs) creates client commands only,
without a local runtime, tray, Rio process or provider credentials. Swift owns
system microphone/output routes; endpoint entry uses explicit Connect/Recover.
For a protected host, choose **Pair with Rio**. After foreground return,
choose **Connect / Recover**, inspect the current operation and select
**Enable audio** before using voice. Use **Start** only for a new operation.
A saved `tcp://` address cannot authenticate a paired Rio. Replace it with
the protected host address. Use **Connect / Recover** for an existing pairing;
Kiki rejects the old address without redirecting it.
The collapsible Audio status panel updates passive native metadata automatically,
including before Connect. It does not start audio; unknown/uninitialized values
remain explicit. See [status caveats](../docs/ipc/remote-client.md#passive-audio-status).

The [remote guide](../docs/ipc/remote-client.md#ios-build-install-and-run) owns
prerequisites, generated Xcode project setup, build/install/run commands and
separate software, simulator and physical qualification. The
[backend module](../crates/kiki-desktop/src/README.md#ios-client-and-native-media)
explains the Rust/Swift ownership and focused test commands.

## Deployment settings

The launch target fixes the running mode: **Rio client** for Frontend and
**Local runtime** for Integration. Open the other app to use its tools.
The iOS app always runs as a client. If startup reports invalid configuration,
correct the file at the displayed path and restart Kiki.

## Rio client mode

### Run General Rio

On Windows, launch the installed **kiki-frontend.exe** next to **kiki-rio.exe**.
On macOS, [build the app bundle](#build-the-macos-app-bundle) and
launch **Kiki.app/Contents/MacOS/kiki-frontend** from the packaged app.
Its bundled **kiki-rio** is in the same directory. The normal Kiki bundle entry
opens Integration.

In **Run General Rio**, choose **OpenAI** or **Grok**. Frontend starts the
bundled service for General conversation and verifies its connection. Select
**Start** on the conversation screen to begin provider setup. **Disconnect**
drops Frontend's attachment. **Recover General Rio** reconnects to the same
running child after Disconnect or device recovery. **Stop General Rio** closes
the attachment and stops the child started by this Frontend.
See [supervised Frontend admission](../docs/ipc/rio-voice-v4.md#supervised-frontend-admission).

### Standalone and remote Rio

On Windows and macOS, Frontend's **Local Rio** menu offers **Start or reuse
local Rio**, **Disconnect**, and **Stop local Rio**. Put the
[Rio CLI](../kiki-rio/README.md) beside the Frontend executable or build it in
the `kiki-rio/` directory of the same development checkout. The Start action
uses the standalone deterministic configuration. Frontend verifies the local
managed Rio instance before attaching over v4. Reopening Frontend attaches to
the running instance and waits for an explicit **Start** before starting a new
conversation. **End** ends the conversation, **Disconnect** drops Frontend's
attachment, and **Stop local Rio** stops the service. Remote connections offer
**Disconnect** in the Rio menu.

When a same-user Rio is running with a protected pairing profile, Frontend and
Integration Settings provide **Local Rio pairing**. Use **Add client** to
display a code and the current connection address. **List paired
installations** shows each device and app with its current enrollment handle. Confirm
**Revoke** to remove the selected installation from that Rio. These controls
operate on the same computer as the Rio host.

To pair a desktop app, choose a host using **Find Rio Hosts** or enter its
address manually under **Pair this installation**. Enter the invitation code
to complete pairing. Each app installation keeps its own credential in Windows
DPAPI or the macOS login Keychain. Desktop apps under the same OS account
share one routing device ID. If Rio asks for re-enrollment after an upgrade,
use a fresh code for each affected installation. Existing settings and prompts
are retained. Frontend can connect its voice session
using the saved pairing. Integration can pair and verify the saved credential
from Settings. [Rio local lifecycle](../docs/ipc/rio-local-lifecycle.md#issue-a-pairing-code)
describes host authority and listener behavior.

In Windows and macOS settings, **Local Rio Memory** calls
`host_rio_memory_startup` on demand. It shows the
[startup report](../docs/ipc/rio-local-lifecycle.md#memory-startup-results)
from the same-account local service, even when the voice client uses a
different host. A new request clears the previous snapshot.

On macOS, the default local target and a saved default socket path select
managed Voice v4. Leave `KIKI_RIO_CLIENT_ENDPOINT` unset for managed discovery.
The environment and **Rio Host** reject legacy `tcp://` values.
For a separately configured standalone listener, set
**Rio Host** to an [explicit v4 loopback endpoint](../docs/ipc/remote-client.md#run-v4-on-one-mac)
such as `ws://127.0.0.1:7202/voice` to attach to standalone Go Rio.
Connect / Recover reapplies the saved device choices that are still available.

The client displays the conversation mode reported by Rio over the selected
[Voice v4](../docs/ipc/rio-voice-v4.md) connection.
General and Training display Core
actions as not applicable and hides DCS observed-action feedback; DCS retains
its independent Core-action readiness. Unknown or inconsistent mode reports
cannot enable voice controls. The [General voice spec](../docs/specs/general-voice-chat.md)
owns DCS-free behavior and its [qualification boundary](../docs/specs/general-voice-chat.md#qualification-boundary).
The actual-peer General harness exercises this Rust client with production Rio
without Core. Its fixture input/output does not establish real microphone or
audible playback qualification.

The [Rio deployment matrix](../docs/arch/rio-boundary.md#deployment-and-resource-matrix)
describes Kiki Integration and Kiki Frontend voice. Client mode uses the shared
Frontend gateway without Integration PCM or Core audio.
The [remote guide](../docs/ipc/remote-client.md) owns loopback and paired host
setup and qualification limits. On macOS, Connect / Recover for the default local target or its previously
saved socket path checks the same-account managed Rio. If it is absent, choose
**Run General Rio** for an app-owned service or select a configured Rio Host.

The Rust/Tauri Frontend is Kiki's first native Rio client under
[ADR-021](../docs/adr/conversation-provider-and-core-simulation.md). Its Rust
worker attaches to the selected voice endpoint, checks protocol version
and drives explicitly admitted PTT capture and playback. Start either product
with the commands in [Application Roles and Lifecycle](../docs/specs/application-roles-and-lifecycle.md#app-01--explicit-roles-and-activation).

The Rust client owns device selection, microphone capture, PTT and media
transport. The React/Tauri frontend owns session controls, transcripts,
connectivity and action feedback. Rio owns provider sessions and Core owns
cockpit validation. **DCS observation** shows state from the selected local Integration on macOS and Windows.
On Windows, choose the target in **DCS observation**. On macOS, use **Select
local Integration** in the conversation Settings. Status,
conversation/history and diagnostics use a passive attachment, and Retry
opens a fresh attachment after a disconnect. See the
[feature map](../docs/arch/ui-observability.md#frontend-dcs-feature-map)
for displayed data and history coverage.

Use Kiki Integration for cockpit audio, PTT, VR and runtime settings.
Use Kiki Frontend for conversation device selection and the Rio connection.
See [Windows desktop roles](../docs/getting-started.md#windows-desktop-roles)
for the native entrypoints and
[configuration recovery](../docs/specs/application-roles-and-lifecycle.md#app-03--safe-defaults-and-recoverability)
for Integration save and application outcomes.

Client mode uses Ionic React for a bounded conversation screen. Start/End and
hold-to-talk remain below the independently scrolling transcript; mode, session
status and recovery stay above it. Settings contains device selection, endpoint,
readiness details, local Integration selection and DCS observed-action feedback.
Done closes Settings; recovery information remains visible in its footer.
In the Windows or macOS Frontend, open **Settings** → **Conversation prompts**
to edit [General settings on the connected Rio](../docs/getting-started.md#edit-general-settings).
Use **Save DCS prompts** for the local copy used at
[voice Start](../docs/ipc/rio-voice-v4.md#provider-and-client-migration-requirements).
Session controls stay on the conversation screen. Device labels use system-provided
names while selections retain stable IDs; unavailable names fall back to IDs.
Device selection is
disabled during an operation or pending deployment restart.
The app enables the
[document observation bridge](../docs/ipc/integration-admin.md#native-desktop-and-mobile-observation)
while the conversation screen is visible and foregrounded. Blur and navigation
release the captured push-to-talk gesture. A visible desktop Frontend keeps
the current Character response playing across focus changes. Only Character
polls continue to check playback ownership while general observation is paused.
Hiding the document, leaving the conversation screen, losing ownership,
ending the operation or disconnecting stops playback. Returning to the window
does not replay audio or press PTT again.

Temporary observation failure also
releases held PTT and preserves the active session until the native source or
operation changes, or the user explicitly ends it. Retry resumes recoverable
observation failures. If subscription removal fails, the app asks the user to
restart Kiki. An End rejection remains available when observation recovers the
same source and is cleared when a different source is confirmed. Returning to a
visible document resumes observation even before a focus event. Connect / Recover
stays pending across a view remount until the native command confirms its outcome. The
coordinator then resumes eligible reads without replaying voice commands.


Pilot messages align right; Rio/Tower messages align left. Instructor messages
use a quieter inset treatment. Labels come from admitted transcript metadata,
never dialogue inference; missing Training role information displays Rio.
Each utterance occupies one message: streaming text updates that message in place,
and the final transcript replaces its provisional text.
Text wraps, including long words. Focus the transcript to use arrow keys,
Page Up/Down and Home/End. New messages follow when within 60 pixels of the
bottom. Reading earlier messages pauses following; **Jump to latest** resumes it.
The live buffer retains at most 128 entries. When an entry being read expires,
the view moves to the earliest retained entry and explains the retention limit.
Disconnect clears the buffer; Start/End do not independently clear it.

The layout verification target is 800×600 desktop pixels, with responsive
390×700 phone composition. This does not impose a native minimum window size or
qualify iOS transport/audio. Client theme overrides are scoped to the client surface; existing runtime views
keep their presentation.

Local-only
commands are rejected by Tauri before runtime State lookup. The window displays
the selected endpoint and refreshed service, provider, device and Core
readiness. Start is available when Rio has authorized a compatible mode and the
service and devices are ready, even
before provider readiness; Rio's Start reply grants the operation. End/quit
release only owned client state and leave external services alone.

Recovery guidance distinguishes a missing Rio service, provider configuration or
credentials/authentication problems, and local microphone/playback readiness.
Start Rio separately when unavailable; check provider configuration, credentials
and connectivity in Rio for provider failures. For media loss, check microphone
permission and selected devices. Use End and device selection or restart Kiki
when cleanup requires it. A Voice v4
reconnect reads Rio's current operation and follows the
[v4 lifecycle](../docs/ipc/rio-voice-v4.md#provider-and-client-migration-requirements).
Select Start when the attachment is idle. Retired input and output stay retired.
Service startup remains with the host, and General and Training never ask the
user to start Core.

Rust owns the connection and buffers local PTT capture until Rio grants
the utterance. Readiness opens no input stream. The device stage
checks conservative CoreAudio timing every 50 ms for output progress, watches
the system default-output route
during playback, and watches selected input properties during admitted capture.
Callback handoffs use preallocated bounded rings;
the worker consumes that progress for wire reporting. No continuous pre-roll
is used.
The [native session spec](../docs/specs/native-client-voice-session.md) owns
client behavior and the historical live-provider and physical journey evidence.
Automated device tests use simulated input and output.
The [qualification record](../docs/specs/native-client-voice-session.md#qualification-record-2026-10-05)
records the two earlier adapter failures, the separate third adapter pass and
four journeys with built-in devices. The fourth produced an operator-reported
smooth reply and a corroborated simulated Core action, with a fresh Start/End and
normal GUI quit leaving external services alive. Zero acoustic trials were
measured. The inventory listed no headset; built-in-speaker use does not qualify
echo handling. Acoustic timing, the broader fault campaign and separate headset/echo
qualification remain evidence limitations outside the scoped first-Mac acceptance
gates. Protected Mac↔Windows Core/DCS, real DCS effects, sustained use, device
recovery, arbitrary networks and Windows OpenAI parity remain unqualified.

Native media [operation and cleanup logs](../crates/kiki-desktop/src/native_media.rs)
use fixed phase, category, and outcome values through the existing local logger.
Observed worker/control results and actual pause, join, or listener-removal
outcomes are separate evidence; returned boundary errors retain ordinary error
precedence. Client recovery text follows ordinary status updates while local
media is ready; an unresolved local-media fault stays visible while local
readiness is revoked. Logs do not establish first cause, complete chronology,
acoustic timing, or physical cause; missing evidence remains unknown.

### Conversation presentation preview

From `desktop/`, run
`node node_modules/vite/bin/vite.js --config preview/conversation.vite.config.ts`
and open `http://127.0.0.1:1438/conversation.html?scenario=active`.
The passive [ConversationView](src/components/ConversationView.tsx) and
[ClientTranscript](src/components/ClientTranscript.tsx) use production Ionic
components and styles. Typed scenarios cover idle, starting, active, requesting,
transmitting, device/service/provider unavailability, paused observation,
recovery, cleanup failure and long transcripts. Scenario selection or **Reset
scenario** remounts only local scenario state; the preview imports no native
observation, bootstrap, transport or settings controllers. Intent logs describe
callbacks, never native admission or effects.

The separate actual-host harness runs with
`node node_modules/vite/bin/vite.js --config preview/conversation-host.vite.config.ts`
at `http://127.0.0.1:1439/conversation-host.html`. It imports the production
ClientView/observation owners against a strict test-only IPC replacement, with
bounded Start/provider-ready/PTT/End transitions. It cannot fall through to native
IPC. The host entry refuses to import production owners when opened through a
preview server that lacks the mocked transport aliases. Keep this harness graph
separate from the passive entry.

Run `node node_modules/@playwright/test/cli.js test --config e2e/conversation-preview.config.ts`
and the corresponding `e2e/conversation-host.config.ts` command for real Ionic
checks at 800×600 and 390×700. These cover modal dismissal/reopening, focus,
PTT intent/release, streaming replacement, long text, reading position and
retention feedback. Existing composition/observation tests own the broader
reservation, late-cancellation, source-replacement, cleanup and HMR evidence.
Production builds and ordinary application URLs exclude both entries and the
mock transport. Browser results establish rendering and intent dispatch with
scripted replies; they do not qualify native audio/PTT cleanup, devices, live
providers, iOS or DCS effects.

## Shared Integration settings

Audio and global PTT edits share the complete Runtime settings draft and one
revisioned save with the remaining settings.

On Windows, selecting a specific microphone or speaker saves its native WASAPI
endpoint ID, even when the device is marked **Default**. Display names can be
shared by multiple endpoints. Choose **System default** to follow the system
setting instead; this saves `null`.

Settings retains an unavailable selection and shows its status. A legacy
Windows name stays saved until you choose a replacement. It resolves only
when exactly one active endpoint in the same direction (input or output)
has that exact name. On platforms with name-based choices, Integration saves
the discovered name. Busy or unavailable temporary media alone does not
prevent saving a mapped name.

Volumes use fractional percentages. Invalid input
blocks saving until corrected, and a stale or unknown save requires an explicit
reload. Aircraft TX slots have their own resource and capture review; the saved
PTT enabled value is not a flight kill switch. Saved application outcomes and
unsaved edits are separate. See the [desktop workflow spec](../docs/specs/desktop-ui-workflows.md).

### Runtime settings presentation preview

Run `npm run dev:settings-preview` from `desktop/`, then open
`http://127.0.0.1:1435/?scenario=ready&host=integration`. This separate local
entry imports [RuntimeSettingsView](src/components/settings/RuntimeSettingsView.tsx)
and production styles directly, without SettingsModule, Tauri initialization,
device discovery, credentials or temporary native actions. The production
ResourceEditor supplies the same view with owned drafts and callbacks.

The Scenario selector opens loading, read-failure, defaults, ready, edited,
pending-save, stale-rejection, unknown-save, restart-required and
mixed-application and cleanup-unconfirmed states, with a passive aircraft PTT
form. The `scenario` query parameter opens each directly;
`host=frontend` uses the Frontend content styling. Both host compositions are
visual wrappers only: they do not prove authenticated attachment, visibility,
native initialization or retirement.

Static edits and Save update only the mounted scenario's props. Reload restores
the selected fixture. Scenario changes, host changes and **Reset scenario**
remount that scenario, discarding its draft and displayed outcomes; no shared
store, timer or real transport exists. These are presentation examples, not
controller save simulations. Add typed states in
[preview/scenarios.ts](preview/scenarios.ts), keeping the direct passive-view
import boundary and fresh per-mount data.

Run `npm run test:settings-preview:browser` for direct-entry, field interaction,
reset, host-style and network-boundary browser checks. `npm test` also runs the
passive-view checks, actual ResourceEditor preservation tests, and full Vite
module-graph/output/normal-URL isolation checks. The separate
[scripted controller fake](test-support/runtimeSettingsFake.ts) implements
existing SettingsOperations, rejects unsupported/unplanned operations and
provides controlled deferred replies. It has no native/service/hardware fallback
and is never imported by the static entry. Normal development URLs refuse
preview/fake sources; ordinary builds have only the production entry and reject
preview/fake modules in their graph. Preview builds do not write an application
distribution.

### Actual settings host browser scenarios

Run `npm run dev:settings-hosts` from `desktop/`, then open
`http://127.0.0.1:1436/hosts.html?host=integration&scenario=healthy`.
This second entry in the existing preview tooling imports the real App after
installing explicit Tauri IPC/event substitutes. It keeps the passive preview's
graph separate. `host=frontend` selects the fixed desktop Frontend conversation
and its real Ionic modal; `host=windows` selects the fixed Windows Frontend's
DCS observation surface and source selection. The platform declaration is fixture
input, independent of the browser's actual OS.

The typed [host scenarios](preview/hostScenarios.ts) provide `healthy`, `partial`
(Environment unavailable independently), `unsupported` (temporary capability),
`mixed` (saved/applied/restart-required/failed fields), `temporary` and
`late-read` (manually released Environment replies). Device catalogs include
duplicate labels, busy and unplugged devices. Each document/session gets fresh
resource objects and operation controls. Navigate to another scenario URL or
reload to dispose/reset the document; no action replays on reopen.

Run `npm run test:settings-hosts:browser` for the actual compositions. The suite
uses the same [strict fake](test-support/runtimeSettingsFake.ts) as controller
tests, with explicit typed scripts; unplanned commands/actions fail verification.
It controls admission replies, operation state, revocation acknowledgement and
cleanup status separately. Checks exercise cancellation before a late acquire,
retired replies, Integration tab hide/reopen, modal Done/Escape dismissal and
native visibility retirement. The Windows observation check changes the local
source and verifies that Frontend leaves Integration settings commands idle.

The actual desktop compositions run at 800×600. The real client modal also runs
at 390×700 with production controls/styles, focus and vertical scrolling; shared
settings fields wrap within their host. This does not qualify the full fixed
250-pixel-sidebar Integration shell for mobile use. Browser runs save a small
set of Integration/modal PNGs under `test-results/settings-hosts/`, plus render
environment attachments (Chromium version, OS release, viewport and font stack)
and IPC diagnostics. Review these run-specific screenshots alongside assertions;
they are not cross-platform pixel baselines.

Native window visibility notifications, settings grants/sessions, target
selection, resource reads/writes, device catalogs and temporary operation/status
replies are substituted. Native conversation observation is explicitly
unavailable; DCS observation admission is inert. No service, hardware, socket,
audio stream, PTT operation or native cleanup runs. A release acknowledgement
does not prove execution or cleanup success. Browser requests are confined to
the local Vite origin. Existing native/adapter tests and native scenario
inventory remain separate. Production graphs, output and ordinary development
URLs exclude both preview entries and their scripts/fake; `npm test` checks all
three graphs and ordinary URL exclusion.

### Connected hosts and configuration ownership

[SettingsModule](src/components/settings/SettingsModule.tsx) renders in
Integration Settings after the local owner opens a session. Its injected
[SettingsHostAdapter](src/core/settingsHost.ts) uses the generated Runtime
types. See the
[administration guide](../docs/ipc/integration-admin.md#temporary-resources-and-lifecycle)
for visibility, attachment and retirement behavior.

Each resource loads independently. A missing owner or partial resource failure
retains the shell and other usable sections, while dependent controls remain
disabled. Direct reads label defaults when reported by the local owner. Every draft retains its read revision; stale
rejection preserves the draft and requires explicit reload/review/resubmission.
A lost reply means unknown outcome and never automatic replay. Saved, applied,
restart-required and failed application are separate, including mixed field
outcomes. Under Aircraft PTT bindings, select a controller and TX slot and choose
**Listen for binding**. Press the button, then choose **Accept binding** to add
the candidate to the draft. Choose **Save Aircraft PTT bindings** to commit
the draft. The button can still trigger its existing flight action during capture.
On Windows, the picker shows registered joystick names when available. Button
codes follow the existing input backend, which can number buttons from zero.
Windows capture accepts physical buttons and hat directions. Analog axes and
mapped analog triggers are ignored while capture keeps listening. Existing saved
axis-derived bindings still work during normal flight input.
See [temporary settings behavior](../docs/specs/application-roles-and-lifecycle.md#app-05--temporary-settings-actions)
for cancellation and resource status. See [APP-02](../docs/specs/application-roles-and-lifecycle.md#app-02--one-configuration-authority)
for writer/storage behavior and downgrade limits.

Windows Integration Settings provides **Sample playback** through a scoped adapter. Choose an Integration output and a bundled sample,
then **Play sample**. Admission displays starting; scoped status supplies native
running, mixer-confirmed result and independent cleanup. **Cancel sample** stops
only that contribution. Hardware audio already submitted may remain briefly
audible. Missing/stale choices, output failure and unconfirmed cleanup remain
visible; reopening never replays a sample. **Refresh sample choices** rereads the
Integration catalog without an audio effect. Assets are embedded in the runtime
binary, independent of loose resource paths. See the
[temporary resources contract](../docs/ipc/integration-admin.md#temporary-resources-and-lifecycle)
for exact output ownership and result semantics. Legacy global audio shortcuts
remain separate from these isolated settings operations.

Visible temporary controls share identical scoped status reads inside the existing
adapter for the profile's minimum refresh interval. Only one wire read is in flight.
Different selectors are never confused; a bounded rejected selector change can
retry after the interval. This lazy coalescing creates no background operation or
cross-session cache, and retains session/revision fencing.

## Current UI Model

- Integration runtime navigation is grouped into **Pre-Flight**, **In-Flight**, and
  **Monitor & Debug**. Monitor & Debug starts expanded and folds only on user input;
  a folded group keeps its active destination visible. Hydration and health updates
  preserve the manual expansion state and the open view.
- Runtime navigation shortcuts apply only while Runtime tools are visible. Comms
  shows disconnected Rio status and a Dashboard Services recovery action before
  the message log; developer PTT controls follow it in a disclosure. The shared
  Radio Panel distinguishes unavailable comms or mission data from an empty
  received roster in Integration and Frontend. `roster_observed` records whether
  a VAICOM recipient field was present, including an empty map; missing flags
  from older producers are unknown. Source and mission replacement clear it.
- **Launch Readiness** and **System Health** identify initial Core hydration.
  When no Core process is reported, they describe Core as embedded without
  asserting a process state; the Dashboard shows the same distinction. An
  explicit Core process is checked for Running independently of Core API
  connectivity.
  Inactive or pending input-level checks and unavailable drop counters are
  advisories. Launch Readiness keeps **Go Fly** available when required checks
  pass. Measured silence during active capture and measured drops block Go Fly.
  Launch Readiness opens **Telemetry** for DCS-BIOS and VAICOM, and opens the
  **Audio & speech** or **Push-to-talk** section in Settings for those checks.
- In Dashboard **Services**, the Rio **Start** and **Stop** controls show the
  pending request and disable both buttons until it settles. A failed request
  shows its reason near the controls and adds one System message to Comms.
  Submitting another request replaces the local feedback. An accepted request
  is acknowledged immediately. Separate observations update service state,
  Core connection, and voice provider readiness. On Linux, Dashboard disables
  Rio **Start** and **Restart**. Linux qualification covers shared logic and fixtures.
  On Windows and macOS,
  Integration can supervise the bundled standalone Rio for local DCS. The
  verified attachment contributes to Launch Readiness after media readiness
  and publishes the current voice transcript to Comms. Restart or recovery
  verifies the replacement connection before it can contribute again.
- Settings surfaces cover **Audio & PTT**, **VR Overlay**, and general configuration.
- Monitor and debugging surfaces include **Voice HUD**, **Radio Panel**, **Action Feedback**,
  **Session Timeline**, **Callability**, and **Intent Testing**.
- **Telemetry** distinguishes a disconnected Core from one awaiting its first
  state. Once state arrives, it offers JSON copying and a keyboard-accessible
  state inspector that captures the requested snapshot.
- **Session Timeline** category toggles expose their selection and can be reset when
  they hide events. Search remains applied on reset. JSON export requests a download
  of the displayed entries in order, including an empty array for zero entries;
  preparation failures are shown locally and can be retried.
- Frontend state is partitioned by ownership under `desktop/src/stores/`:
  - `useConnectionStore` owns Core lifecycle, heartbeat/reconnect handling, staged hydration, and retry state.
  - `useConnectivityStore` owns source connectivity and process status.
  - `useFlightStore` owns comms, flight context, PTT state, and nullable audio health seeded or
    updated from accepted raw `UnifiedState.audio` snapshots, then maintained by live
    `audio-health` events.
  - `useWorldStore` keeps raw `UnifiedState` compatibility for Telemetry/raw state inspection and
    the temporary Dashboard WOW BIOS exception; it is not the pilot-facing lifecycle or domain owner.
  - `useSessionStore` owns live session event streams, transcript messages, Rio status, and PTT
    session correlation.
  - `useUiStore` owns local UI state such as active navigation, device selections, drawers, copy
    feedback, and developer PTT overrides.
  - `useToastStore` owns transient frontend notification messages and dismissal state.
- Cross-module signal ownership and event correlation live in
  [docs/arch/ui-observability.md](../docs/arch/ui-observability.md).
- In Windows Integration, open **VR overlay** and select **Open desktop preview**
  to show the unsaved draft in a standalone window. Select **Cancel preview** or close that window to retire it.
  **Show demo in headset** displays sample widgets on the current headset overlay.
  Select **Cancel headset demo** to remove them. Both previews use the draft
  without saving it. Choose **Save shared settings** to commit the draft.
  [VR preview architecture](../docs/arch/vr-system.md#9-vr-preview-and-config).

Training uses the General attachment and the same native controls and measured
playback. Rio retains the lesson across voice-device loss. Select voice
on an authorized device in the same conversation to resume the lesson.
The transcript identifies Instructor and Tower responses. See
[Radio Training](../docs/specs/radio-training.md) for the exercise and
qualification boundary.

## Runbook and Module Docs

- Setup, run modes, verification, and troubleshooting: [docs/getting-started.md](../docs/getting-started.md)
- Desktop backend command surface and subsystems: [crates/kiki-desktop/src/README.md](../crates/kiki-desktop/src/README.md)
- Shared runtime services, supervision, and PTT runtime: [crates/kiki-runtime/README.md](../crates/kiki-runtime/README.md)
- PTT delivery and failure modes: [docs/ipc/desktop-rio-audio.md](../docs/ipc/desktop-rio-audio.md)
- UI feedback surfaces and signal ownership: [docs/arch/ui-observability.md](../docs/arch/ui-observability.md)
- VAICOM adapter and DCS integration: [crates/kiki-dcs/src/vaicom/README.md](../crates/kiki-dcs/src/vaicom/README.md)

## Quick Start

For Windows role builds, same-root stopped identity initialization and launch,
follow [Windows desktop roles](../docs/getting-started.md#windows-desktop-roles).

Before a raw Cargo production build, run `npm --prefix desktop run build` from
the repository root, then build the role binaries with `tauri/custom-protocol`.
Keep `desktop/dist` unchanged until the native build finishes. The Tauri CLI runs
the frontend build command automatically. The native package generates one
[shared embedded context](../crates/kiki-desktop/src/README.md#embedded-frontend-assets)
for parallel role builds; ordinary compiler caching can stay enabled.


```powershell
# Install frontend dependencies (from desktop/)
npm install

# Run in development mode (from repo root)
npm exec --prefix desktop -- tauri dev
```

## Testing

Run `npm --prefix desktop test -- e2e/native-launcher.test.ts` from the
repository root to check the launcher with a synthetic Frontend. On a readiness
failure, compare the fixture's marker contents and write completion with its
startup and exit records. The focused cases cover a held write, a write error,
and a committed marker that the observer misses.

For a focused conversation accessibility check, run
`npx --no-install playwright test --config e2e/ptt-accessibility.config.ts`
from `desktop/`. The [configuration](e2e/ptt-accessibility.config.ts) runs real
Ionic with the production client view at desktop and compact sizes. Its
[separate mocked IPC host](e2e/ptt-accessibility-host.tsx) requires a test marker
and is installed through entry interception, without passive preview or native
availability discovery. The assertions cover accepted pressed-state feedback,
focus, gesture identity and effect counts; they do not qualify native audio or
transmission. The test stays outside native scenario discovery.

Playwright distinguishes presentation qualification from native application
qualification. The executable [scenario inventory](e2e/scenarios.json) records
all scenario identities, fixture/platform owners and concrete advisory follow-ups.
Check inventory completeness with `node scripts/check-desktop-e2e-inventory.mjs`
from the repository root after installing desktop dependencies.

```sh
# From desktop/: the same navigation/dashboard assertions in isolated Chromium
npm run test:e2e:browser
# Optional local repeatability investigation; ordinary CI runs one pass
npm run test:e2e:browser -- --repeat-each=2
# From the repository root: manual browser harness qualification
node scripts/qualify-desktop-browser.mjs
```

The [browser configuration](e2e/browser.config.ts) owns Vite startup and rejects
an occupied endpoint. Each test gets a fresh context. Its explicit
[command fixture](e2e/browser-state.ts) represents disconnected presentation;
unmodeled commands fail qualification. This proves frontend assertions, not
native IPC, persistence, audio, PTT, VR or Tauri CSP enforcement. The Linux
[advisory workflow](../.github/workflows/desktop-browser.yml) executes the shared
assertions once on PRs and main pushes. Manual workflow dispatch additionally
qualifies deliberate failure propagation and owned endpoint lifecycle after the
suite passes. Run this qualification when changing the fixture, failure injection,
endpoint lifecycle or qualification runner; the local command above runs the same
controls. Windows selection is retained until matched Linux/Windows evidence
justifies moving ownership.

```powershell
# From the repository root, prebuild the Integration alias
cargo build --locked -p kiki-desktop --bin kiki-desktop
# From desktop/: Windows only, owned native application via CDP
npm run test:e2e
npx --no-install playwright test --config e2e/playwright.config.ts e2e/specs/ptt-smoke.spec.ts
```

The native [setup](e2e/global-setup.ts) reserves distinct run-specific loopback
ports for the frontend, CDP and HMR, and exclusively creates its data directory.
By default it selects the checkout's `.kiki-dev`; an existing directory is
refused. To leave unrelated checkout data untouched, set the existing
`KIKI_DATA_DIR` variable to a fresh absolute path before starting qualification.
The parent must already exist, but do not create the selected directory: setup
creates it exclusively and refuses any existing target. Choose a trusted parent
outside the checkout and CI automatic-cleanup locations so uncertain cleanup
can retain the evidence. Blank or absent overrides keep the default refusal.
Native qualification forwards the selected directory through `KIKI_DATA_DIR`,
so both default and custom allocations report `custom` mode and omit the `DEV`
badge. The shared navigation assertion checks the reported app mode; the browser
fixture retains `dev` mode and explicit visible-DEV coverage. Application
resolution semantics are unchanged. From the repository root,
`node scripts/check-desktop-dev-badge.mjs` checks this shared assertion against
controlled Chromium DOM states, including wrong badges and unknown modes. It
uses the existing Playwright Chromium installation and supplies no native or
application-execution evidence.
Ordinary development keeps its configured port.
The selected endpoints and launch phases are recorded in
`desktop/test-results/native-endpoints.json`. Socket reservations are held
until launch; a subsequent bind race fails rather than adopting an unrelated
listener or falling back to a default port. Every selected listener must match
a captured owned PID and UTC creation identity before readiness HTTP or CDP
interaction. It never reuses an ambient app or removes pre-existing data.
The launcher passes the selected CDP port as repository-owned browser arguments
through Tauri's per-run CLI configuration. The same configuration sets
`appDirectoriesOverride.localData` to the freshly allocated private profile:
this isolates Tauri local-data consumers as well as the default Windows WebView
data directory. It does not depend on WebView2 environment overrides being
honored. Ordinary development retains its frontend 1420 and Windows debug CDP
9222 defaults. The forced checkout-local Cargo target binds the
launched app to that checkout; CDP listener identity and the app's bootstrap
configuration path must match the owned launch and selected data directory.
Owned data and the profile are removed only after confirmed process shutdown;
uncertainty retains them and fails qualification. Selecting external test data
does not protect old checkout data from CI workspace cleanup; that cleanup must
preserve unrelated data independently. Each native test reloads the
owned page, awaits navigation to the allocated origin and bootstrap hydration,
and resets PTT listening in teardown.

The [PowerShell launcher](../scripts/run-e2e-launcher.ps1) delegates startup and
cleanup to this same setup. Its legacy `-SkipBuild` argument fails because
an already-running app cannot establish fixture ownership. The
[wrapper regression](../scripts/run-e2e-launcher.cleanup.test.ps1) verifies
argument/result propagation and caller-state restoration; actual native
process-identity/cleanup tests belong to [global-setup.test.ts](e2e/global-setup.test.ts).

The native configuration registers a separate runner-owned teardown before
setup starts. On interruption it requests cancellation, joins setup (including
its current bounded readiness observer), then awaits idempotent cleanup. This
keeps disposal and retained evidence behind the observer's settlement while
preventing a later launch from escaping teardown. A genuine query failure still
fails setup after cancellation; cancellation does not suppress its cause. The
[native launcher](e2e/native-launcher.mjs) waits on a private IPC grant before
creating application children. Setup captures its exact root
identity first. Its hidden separate console keeps a runner Ctrl+C from
destroying the launcher before runner-owned cleanup can join startup and stop
the owned tree. Missing ownership or uncertain shutdown still fails and retains
resources. Fixed application endpoints still require serialized qualification;
frontend port isolation does not establish parallel native
qualification.

Both configurations record every attempt, disable automatic retries, and write
traces, screenshots and structured reports under `desktop/test-results/`.
Native startup stdout/stderr are retained there even before CDP is available;
no browser trace exists before a browser connection. Unconfirmed native
shutdown or data/profile deletion fails qualification. Uncertain shutdown
retains the exact owned resources: remove them manually only after confirming
the related processes have stopped. The native cleanup unit simulations are
not substitutes for the Windows-only process and wrapper regressions.

Run `npm run test:windows-listeners` from `desktop/` on Windows to verify live
listener ownership. These integration cases are excluded from the default
`npm test` suite, which retains simulated ownership coverage.

Windows qualification runs current process/wrapper regressions, a clean full
positive suite, deliberate startup/assertion/teardown failures, occupied selected
CDP refusal and unrelated development-port coexistence through the
[hosted controls adapter](../scripts/windows-hosted-controls.mjs). It invokes
the existing harness directly, with fresh owned data/profile/endpoints per case.
Expected negatives need the exact intentional-error marker, nonzero normal exit,
completed owned cleanup and absence of owned processes/data/profile; unknown
ownership or an infrastructure error fails the attempt. The foreign listener
must survive without receiving test traffic. Negative diagnostics are archived
before the final positive result used by the candidate receipt.

Actual startup and ready-phase console Ctrl+C controls qualify cancellation,
joined cleanup, hidden-console and launch-ownership behavior. Refresh those
controls when those mechanisms change. Accepted source-bound controls may be
retained when the mechanisms are unchanged, with their original revision, host,
phase and limitations. [PR #401](https://github.com/ryumiel/kiki/pull/401) retains
startup and post-native-ready/pre-worker interruption evidence on that basis.
This does not establish actual hosted console interruption. Node process signals
and unit cancellation simulations are not actual console Ctrl+C proof. The
hosted adapter records this limitation; it adds no interruption driver or outer
Job/console wrapper. A hang, timeout or uncertain teardown fails without a
positive receipt; VM disposal is not called successful harness cleanup.

`KIKI_E2E_TEST_CDP_PORT` selects an explicit test-only reservation for collision
controls. A prebuild prepares default native Cargo dependencies in the same
checkout target tree before readiness polling. Actual Tauri dev per-run
configuration and feature labels may rebuild that output; the final owned launch
and full positive suite remain required. These checks neither execute nor
qualify packaged Release products; their separate lifecycle proof is required.

Native scenarios run through the existing independent manual Windows
qualification workflow; requested failures fail qualification. Ordinary PR CI
does not run that heavy workload. Browser scenario promotion follows the
[qualification/promotion contract](../docs/adr/ci-platform-ownership-and-merge-gates.md#qualification-and-promotion).
A passing positive suite alone does not establish full native acceptance or
required scenario promotion. Required negative, cancellation and cleanup
evidence remains necessary.

Remaining mixed/native scenarios have concrete fixture, assertion-hardening or
platform-execution follow-ups in the inventory. Successful browser checks do
not establish those application behaviors, and overall CI success does not
establish native E2E success. Required promotion needs implemented #384 plus
its reliability and intentional-failure evidence.

## Troubleshooting

- Bring-up issues, mode selection, and port/process conflicts: [docs/getting-started.md](../docs/getting-started.md#troubleshooting)
- PTT failure modes: [docs/ipc/desktop-rio-audio.md](../docs/ipc/desktop-rio-audio.md#failure-modes)
- VR shared-memory transport: [docs/ipc/vr-overlay-shmem.md](../docs/ipc/vr-overlay-shmem.md)


### DCS observation presentation preview

The connected `DcsObservationView` owns observation activation and clipboard
writes. Its passive `DcsObservationScreen` renders accepted projections and
history with local tab/search/category state and retry/copy callbacks. The
separate `RadioPanel` and `CallabilityPanel` renderers are shared with the legacy
flight-store and polling wrappers; importing the passive screen does not load
those wrappers, native observation, or capability polling.

Start the existing presentation server with `npm --prefix desktop run
dev:settings-preview`, then open
`http://127.0.0.1:1435/dcs.html?scenario=current&host=frontend`.
The settings preview at `/` remains available. DCS scenarios cover `no-target`,
`hydrating`, `current`, `stale`, `disconnected`, `runtime-unavailable`,
`state-unavailable`, `partial-sources`, `empty-history`, `truncated-history`,
`unknown-history`, `blocked-action` and `long-text`.

The URL selects initial scenario and host styling. Scenario changes, Reset
scenario and host changes remount all scenario-owned UI state with fresh typed
data, following the [runtime settings convention](#runtime-settings-presentation-preview).
Retry and copy callbacks produce local preview feedback; they never start an
observation or write the clipboard. Production continues to own source/mission/
subscription fencing, attachment lifetime and actual external effects.
Host styling is presentation evidence only.

Run the DCS browser checks from `desktop/` with
`npx --no-install playwright test --config e2e/dcs-preview.config.ts`.
This suite starts its own preview server on port 1437 and lives outside native
`e2e/specs`. It checks populated radio and capability rendering, filters, local
copy intents, scenario/host resets and long text at narrow widths. The
`DcsObservationScreen`, `DcsObservationView`, `CallabilityPanel`, `RadioPanelView`
and `settingsPreviewIsolation` Vitest suites cover passive semantics, actual
connected recovery/effects, legacy consumers, complete preview import graphs,
and ordinary-URL exclusion. Run `npm run build` from `desktop/` to verify
production isolation against the actual Vite module graph and bundle output.
Shared Desktop Checks and root `npm run validate:local` both run that build.
Browser preview checks do not qualify native attachment, DCS, radio devices or
clipboard access.
