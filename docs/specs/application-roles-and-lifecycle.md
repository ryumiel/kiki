# Application roles, settings and lifecycle

Kiki Integration owns cockpit settings and diagnostics on the DCS PC.
Kiki Frontend owns its preferences, the local Integration choice for passive
DCS observation, and Rio conversation controls. The
[shared conversation spec](shared-rio-conversation.md) defines paired-service
behavior.

## Purpose and scope

Separate the common Frontend, DCS Integration and Rio lifetimes without changing
Core rules, DCS adapter behavior or supported native conversations. This spec
owns observable roles, settings and lifecycle. The
[decision](../adr/application-roles-and-local-administration.md) owns rationale;
[local administration](../ipc/integration-admin.md) owns protocol semantics.
APP-01 through APP-06 and their acceptance table define the application
split, settings ownership and passive DCS observation.
The [desktop transition roadmap](../roadmap/desktop-ui-and-api-surface-reorganization.md)
owns the target destinations. Component decomposition, migration algorithms,
error-screen design, fixtures and the full Setup/Flying/Review redesign
remain outside this baseline.

## Requirements

### APP-01 — Explicit roles and activation

For debug launches, start the desktop Vite server with
`npm --prefix desktop run dev` in a separate terminal. Launch Frontend with `cargo run -p kiki-desktop --bin kiki-frontend` and
Integration with `cargo run -p kiki-desktop --bin kiki-integration`. The
`kiki-desktop` target is a fixed Integration compatibility alias. On Windows,
first use the same-root stopped initialization and launch steps in
[Windows desktop roles](../getting-started.md#windows-desktop-roles). Frontend
uses application identity `com.kiki.desktop`. Integration uses
`com.kiki.integration`. Rio retains its entrypoint in
[Go Rio guide](../../kiki-rio/README.md).

Frontend fixes its role before loading configuration or allocating services.
Missing, old, corrupt or unsupported Frontend settings cannot select LocalRuntime
or start DCS services. Frontend owns presentation and explicitly selected native
sessions. Integration embeds the runtime and owns the Integration configuration UI.

Application identity, configuration target, process incarnation and runtime
readiness/incarnation are distinct. A second Integration launch for the same
target activates the existing window, never another runtime or writer. A second
Frontend launch activates Frontend. Unproven ownership fails visibly before
allocation. Existing headless operation retains its established uses; this is
not a headless product-host migration or new daemon.

The macOS [Frontend activation adapter](../../crates/kiki-runtime/src/application/frontend_activation.rs)
uses a protected per-user namespace outside the data root. A primary holds
exclusive custody through confirmed cleanup. A secondary can request only
Show over a same-user local socket using the
[private activation contract](../../contracts/frontend-activation.schema.json).
It can wait for setup within the Show deadline. A successful response confirms
the presentation callback succeeded. Physical focus requires separate
observation. Ambiguous custody blocks startup. Offline recovery requires free
custody, matching captured paths and a refused connection to the fixed endpoint.

The Frontend target dispatches Show on the app thread. For offline recovery,
run `kiki-frontend --recover-stale-activation` after the primary exits. The
command completes without constructing the app. Windows uses protected
same-account named pipes for custody and Show. Its secondary acknowledges
accepted main-thread scheduling; observe window visibility separately. Closing
the Windows Frontend fences local work before releasing custody.

### APP-02 — One configuration authority

[AppPaths](../../crates/kiki-core/src/paths.rs) resolves a protected settings
root for each app in the selected installation context. Development and
installed contexts use separate roots, including separate Integration
administration identities. The operator can set diagnostic and history
destinations independently through the
[app data settings](../getting-started.md#app-data-directories).

Integration owns runtime settings, DCS/audio/PTT/applied VR configuration,
per-aircraft bindings including automatic updates, and the existing runtime
environment/legacy xAI credential store. Frontend owns its distinct
`config/frontend.json` presentation, selected-target and native-device preferences.
Rio's [provider credential source](../../kiki-rio/internal/voice/openai_credentials.go)
retains its custody; neither app copies or receives those secrets. Core tokens
and Integration administration credentials retain separate purposes.

The configuration owner admits Integration settings, audio/PTT shortcuts,
aircraft persistence, environment updates, migration, and headless and CLI
writes. Frontend cannot open a writable Integration settings session or request
an Integration settings change. The Integration product administration endpoint
rejects remote settings, credential and temporary lease mutations, including
requests from older Frontend builds.
Live CLI mutations go through the owner. Explicit offline CLI mutation uses the
same validation/commit boundary only after exclusive ownership, without starting
DCS. Contention cannot fall back to direct whole-file writes.

Each independently committed resource has an opaque revision that cannot collide
after replacement, migration or restart. Mutations require the revision read;
the owner serializes admission and commit. Stale edits change nothing and require
reload plus explicit resubmission. No implicit last-writer merge. Cross-resource
atomic transactions are excluded: batch results identify committed, rejected and
unattempted resources. A failed commit preserves committed bytes and revision.

Report persisted, applied, restart-required and apply-failed separately. Saved
configuration does not imply successful runtime application or automatic rollback.
Secret reads/events expose presence/status only. Explicit replacement/removal
does not accept a masked placeholder as a secret value.

#### Settings implementation and recovery

The runtime [configuration owner](../../crates/kiki-runtime/src/configuration.rs)
and core [storage guard](../../crates/kiki-core/src/configuration_storage.rs)
provide one process-lifetime root lock and serialized resource admission for both
settings hosts, desktop shortcuts, automatic aircraft persistence, headless and
explicit offline CLI. UI adapters use an already active owner. Observing a
disconnected shell never creates a runtime owner. CLI settings inspection reads
the guarded persisted files without acquiring writer custody.

Only version 3 is supported for `config/settings.json`. CLI inspection and
startup, Headless and Integration use defaults only when both settings and
their recovery file are absent. For v1, v2 or an omitted version, they report
that support has ended and v3 initialization is required. Invalid or unsafe
settings also block startup and edits. A failed read never enables DCS
auto-detection. Stop all writers and preserve the original files separately
before initializing fresh settings or restoring a verified v3 copy.

Reads never convert or copy files. The explicit owner preparation operation
classifies the fixed settings, environment and catalog-recognized aircraft
resources before converting eligible aircraft bindings. It reports each resource
outcome. Product startup and local transport binding have separate admission
requirements.

A commit replaces values and a fresh generation together. Settings retain v3
fields plus private `_kiki_configuration.generation`; aircraft files use a
`format_version: 1` envelope with generation and `bindings`; environment files
carry a reserved generation comment. External revisions also bind the owner
incarnation and resource observation epoch, so restored bytes do not revive old
editor tokens. Missing files have stable owner-issued default revisions until
first commit. Corrupt/newer/malformed input remains intact and blocks that
resource's writes. Failed precommit leaves bytes/revision unchanged; diagnostics
or application failure after replacement retain committed status.

Preparation keeps classified aircraft originals in
`aircraft/<id>/ptt-bindings.legacy-recovery.json` before replacing aircraft
bindings. Matching recovery permits retry once its durability is confirmed.
Unsafe or invalid recovery requires explicit repair. When authority is absent or
invalid and a recovery entry exists, preparation blocks and reports its fixed
location for manual repair. It preserves the entry and leaves authority as found.
An existing valid `config/settings.legacy-recovery.json` beside valid v3 settings
is retained without replay. With missing settings, that recovery entry requires
manual repair and blocks inspection, startup and edits. No settings conversion
or recovery copy is created. The environment file stays in its existing custody
without a backup copy.

A committed migration reports its installed generation even if durability or
readback could not be confirmed. A missing migration revision means a later
successful read is needed to obtain an editor token. **Downgrade is unsafe.** Older
binaries do not honor the root lock or decode the aircraft
envelope and may overwrite it as though it were absent.

Startup applies the current revision's lane volumes and applicable bindings
under the same owner admission as settings commits. The first aircraft activation
applies the full binding map while its aircraft context remains stable. It
seeds an absent aircraft document from current global settings. If aircraft
validation rejects the seed or an I/O error prevents replacement, the owner
checks that the same aircraft revision still represents an absent document.
Startup can then apply those global bindings temporarily in the matching
aircraft context. The runtime logs the application result. A failed read leaves
runtime settings intact. The startup watcher can retry an initially blocked
or inapplicable global PTT restore when its first readable context is global
and the startup revision is still current. If live application of a committed
revision is blocked, the owner reports apply-failed and retains that revision.
An explicit resubmission can retry failed fields.

Lane volume saves apply through the owned mixer. Bindings apply only to the
matching active aircraft/global context while no transmission is active. Device,
speech, DCS, xAI, environment and VR edits initially report the relevant restart
requirement; saving never restarts Rio/devices. Unsupported service/PTT-enable
effects remain not-applicable. Per-field state retains mixed restart/apply-failed
outcomes. The shared settings module enables each temporary action only when
Integration advertises its isolated lease owner.

### APP-03 — Safe defaults and recoverability

Integration labels role-safe defaults when the local owner confirms that no
settings have been saved for the resource. Settings shows the confirmed
outcome of explicit saves. When application
details cannot be read, Settings shows that failure alongside any confirmed
save result and offers a reload to check the current state. Supported aircraft
migrations have one owner and recoverable retained input. Corrupt or unsupported
settings remain intact and block affected writes rather than being overwritten
with defaults. Recovery identifies the authoritative copy and handles superseded
sensitive copies without intentional credential duplication or silent reader
redirection. The configuration owner supplies the
[supported field classifier](../../crates/kiki-runtime/src/configuration.rs).
Integration admits a marked configuration root only when the two protected
identity records agree with each other and the canonical path and native
fingerprint of the held root. A copied or replaced root with different
observations requires explicit stopped-owner recovery. A known restore or
relocation requires deliberate reset and reattachment even when current
observations still match. Native identity observations describe the current
root and cannot establish its history.

On macOS, automatic first-time initialization requires both identity records
and the fixed administration endpoint to be absent. The guarded root may
already contain either or both Frontend-owned files at the immediate paths
`config/frontend.json` and `config/.frontend-preferences.lock`. Under held
Integration writer custody, Core checks for a valid preference document and
an empty lock file. Each present file must be readable, protected, owned by
the current user, regular and single-linked. Core checks the held root and
config directory and refuses swapped paths, symlinks, unexpected files and
indeterminate observations. Initialization preserves both Frontend files.

Where Linux does not support the administration transport, local
operation can proceed under held configuration custody when guarded
inspection proves both identity records absent. An inaccessible record
or unsafe path requires refusal. A surviving record requires a valid
committed pair. This local admission creates no administration identity or
endpoint. Resource validation and migration still govern flight startup.

Inspection is read-only and can run while a writer holds custody. A pending
pair blocks ordinary startup. Explicit finish requires a matching pending
pair and confirmed durability before committing the same identity. Windows
requires an explicit stopped `--initialize-identity` for an absent pair or
`--finish-pending-identity` for a matching pending pair. Both reserve the Admin
name and hold the root writer until retirement is confirmed. Ordinary Windows
Integration startup requires the matching committed pair.

### APP-04 — Independent lifetime

Windows Integration accepts explicit Show, Hide, Quit and Status CLI actions for
the selected existing local identity. Command invocation never launches a primary,
initializes or repairs identity, or acquires devices. Show/Hide use the existing
window and presentation handlers; Status observes without focus or recovery.
Runtime readiness, presentation and retirement are independent observations.
See the [CLI guide](../tools/integration-lifecycle-cli.md) for invocation and output.

Nonwaiting Quit success acknowledges admission only. Before submitting waiting
Quit, the caller validates and retains this authenticated instance's protected
retirement event and exact process handle. Success requires known acknowledgement
followed by both the event published by the existing confirmed-cleanup owner and
normal zero exit of that exact process within one five-second post-acknowledgement
deadline. Zero exit alone, including framework or OS session-end termination, does
not confirm retirement. Ordinary event-loop return preserves native nonzero and
setup-failure outcomes. Disconnect and timeout cannot imply successful retirement.
The caller never reconnects to a replacement, cancels owned cleanup or force-kills
the application. Malicious same-user processes and compromised accounts remain
outside the local trust boundary; this is not tamper-proof exit attribution.
During administration teardown, Status may report query-unavailable. Endpoint
absence alone is not proof of not-running while configuration custody is held.

Closing or hiding Integration hides its window while preserving runtime,
administration and flight resources. Show activates that window without restarting
runtime or acquiring media. Frontend exit releases its own native operation and
temporary leases but leaves Integration and externally owned Rio running.

On Windows, the native Integration menu and the notification-area menu both offer
**Show Integration window**, **Hide Integration window** and **Quit Integration**. If tray creation fails, the same window
opens with that menu available. Launching Integration again shows the existing
window, including after X or Hide when the tray is unavailable. Minimize/restore
remains distinct from hide/reopen and does not restart runtime.

Explicit user-initiated authorized Quit, including through the local adapter,
stops new Integration work, revokes temporary leases, stops its runtime and owned
children, then exits. It does not kill externally launched Rio or undo already
dispatched Core actions. There is one explicit Rio supervisor; neither app adopts
another owner's service implicitly.

Normal runtime launch publishes Ready only after binding the HTTP and Core
control listeners and checking critical Core availability at the same lifecycle
decision that fences retirement. Startup failure publishes an unavailable
runtime and retires the resources already acquired. The configuration owner
remains available for repair after supported endpoint admission. **Restart
runtime** in Integration Settings requests a fresh runtime after confirmed
flight retirement. Application Quit permanently closes restart admission. Unsafe storage or endpoint ownership aborts before
dependent startup. Shutdown failures remain available to the user.

If Windows Integration cleanup outlasts the Quit timeout, its status remains
available to the user while the existing worker continues cleanup. Integration
retains its resources until retirement is confirmed. Repeated Quit requests
leave that worker in charge. If cleanup fails, Integration reports the failure
and retains ownership.

### APP-05 — Temporary settings actions

Explicit capture tests, binding listen, sample playback and VR preview acquire
session/instance-bound temporary leases under the
[administration profile](../../contracts/integration-admin-profile.json).
Cancel, settings dismissal/hide, disconnect, expiry and Quit revoke admission
immediately. The owner retains the native worker through late startup and
cleanup. Startup carries the owner's activation fence into queued or blocking
native work. Final activation is serialized with revocation and checks the
current lease deadline; work that finishes allocating after revocation cannot
activate. Successful completion closes this fence as well. If the cleanup observation expires, the resource stays quarantined
until its worker confirms retirement. Quit also requires confirmed retirement
of the administration endpoint and the application runtime.

Acquire acknowledges admission. Release acknowledges revocation and can be
repeated for an owned retained lease. The still-live settings session reads the
private status and result separately from shared projections. Status records
distinguish the operation outcome from cleanup confirmation. A caller that
loses an acquire reply may look up the caller's acquisition ID in the same
admission. Reopening Settings starts a fresh admission and exposes only coarse
resource health through capability discovery.

Desktop Integration Settings opens a local owner session. Frontend's
visible source-selection presentation grants an explicit local target choice
for passive observation. Selecting a different target closes the presentation
and requires an explicit reopen. A
presentation awaiting the selection result cannot reopen automatically on
show. An uncertain result also requires an explicit reopen.

On Windows, Integration Settings lists its audio inputs and outputs.
Refresh reads the Integration's native inventory and shows
empty, unavailable, in-use and unconfirmed-cleanup states. Discovery is a
read-only operation. The existing flight audio owner retains
endpoint claims through confirmed retirement and arbitrates temporary admission
against both capture and output, including output replacement.

Windows Integration Settings can explicitly select an output and one
bundled voice sample, play it, observe native start/result/failure and cancel it.
Opening or refreshing choices never starts playback. The selected endpoint and
sample generation are revalidated without name/default fallback. An existing
flight output can accept an independently owned sample contribution; cancellation
removes only that contribution and keeps flight/Rio output open. Completion means
the mixer consumed all tagged sample frames and confirmed removal at a subsequent
callback boundary. Audio already submitted to hardware may remain briefly audible
after cancellation; completion does not assert a physical playback-cursor receipt.
Output replacement reserves the incumbent generation before allocation, including
when moving to another endpoint. An unfinished sample blocks conflicting replacement;
retired or failed output never silently migrates or replays its sample.

Window hide retires settings work even when the presentation stays mounted. A
later show may open a fresh settings session for a presentation that is still
open. Dismissal and disconnect retire only the affected session. Reopening
reloads current settings and never repeats an interrupted edit or device action.

Conflicting flight media returns busy. Temporary actions cannot suspend flight,
start normal flight capture, synthesize flight PTT, or stop native Rio sessions.
Cleanup releases only the lease's resources and never reverts applied VR settings.
In Windows Integration, **Open desktop preview** shows the current unsaved
VR draft in a standalone window on Integration. Each lease captures one immutable draft.
Requesting a new preview retires the previous preview from the same admission
before opening it. A different admission cannot cancel or replace that preview.
The window uses sample content independent of flight. It opens without applying,
saving or restoring VR configuration. Observation, Show and state recovery
cannot acquire devices, media, PTT or provider authority.

Windows Integration can explicitly **Show demo in headset** using one
immutable unsaved VR draft. This is a separate temporary kind from standalone
preview. The existing ordinary VR worker publishes built-in sample widgets
through its production shared-memory/OpenXR path; it creates no second producer
or XR session. Ordinary widgets, applied settings and flight suppression remain
independently owned. Ordinary content has priority over demo atlas and placement
capacity. Disabled or unavailable VR, conflicting placement, exhausted capacity,
or a draft cylinder radius different from the applied radius makes the demo
unavailable. Apply a new radius and restart Integration before demonstrating it.

Every demo-bearing publication is serialized with lease revocation. Status means
a matching draft contributed to a committed frame, not that a headset displayed
it. Cancel, Settings closure/hide, disconnect, expiry and Quit remove only that
contribution. Removal is confirmed by an ordinary-only publication; failed
publication retains custody and retries even without animation. Worker shutdown
keeps this obligation before native producer retirement. Reopening or Show never
replays a demo. Built-in sample checklist text does not execute Core checklist
commands or establish their semantics.

#### Controller binding capture

Settings reads controller choices from the Integration that owns flight input.
The pilot selects a controller and a PTT slot and explicitly starts capture.
The selected button still follows normal flight routing while Settings observes
it. An unavailable or ambiguous controller requires a fresh selection.

On Windows, only physical buttons and hat directions are eligible for capture.
Analog-axis-derived presses, including mapped analog triggers, are ignored;
capture keeps waiting for an eligible press, cancellation or its existing expiry.
This applies to axis motion, startup-held positions followed by jitter, and
threshold crossings. Hat directions remain eligible when the backend represents
them as switches or converts directional axes into button events. Eligibility
uses the originating native control, not its mapped button name. Existing saved
bindings and ordinary flight press/release routing retain their semantics,
including axis-derived bindings.

A successful capture presents a candidate in the initiating aircraft draft.
Accept adds it to that draft. Save submits the selected aircraft and read
revision through the existing configuration owner. Edits, reloads and
presentation replacement discard late candidates. Settings distinguishes
expiry without a press, cancellation, device failure and unconfirmed cleanup.

#### Frontend DCS observation

Windows Frontend shows observation progress, status and diagnostics for the
selected local Integration. Status evaluates attachment freshness, runtime
readiness, state availability and then individual DCS source health. It names
each reported DCS source and its state. A stale or disconnected source makes
the data degraded even when the attachment is current. With no DCS sources
reported, source health is unknown. Rio service readiness is shown separately.

A stale or disconnected observation clears current runtime fields and offers
Retry. When Windows reports that no Integration is selected, **Choose
observation source** opens source selection. Use **Select local Integration**
to confirm the choice. A changed selection refreshes the observation once and
retires the previous attachment before displaying a new projection. Navigation
keeps one observation attachment per Frontend document.

Frontend Status and Integration share the same Radio Panel. When there are no
contacts to display, the panel distinguishes unavailable comms or mission data,
a roster that has yet to be observed, and a received roster with zero contacts.
A mission boundary retires the prior observation until a fresh roster arrives.

Status and Diagnostics expose projected command availability, including recipient
filters and blocked reasons. Frontend reads these fields from the current observation.
Integration owns the spoken phrase catalog. Its phrasebook supports offline search,
complete spoken examples, alternate wording and separate follow-up words. Its tuned
radio filter uses current radio and recipient data. Browsing does not start recognition
or dispatch a command.

Captured radio entries use the current Core's retained IDs. History shows the
selected categories' coverage and filtered count, distinguishing no search
matches from no retained entries. Copy includes only matching selected entries
and their coverage. Recovered Rio and recognition transcripts are unavailable.
Radio capture time is elapsed since that Core's ledger started, with a capture
sequence to distinguish same-tick records; it is neither civil time nor
comparable across Core instances. Live Rio transcript time is the local time
of its last received update. Live voice and action observations show their
observation time to the second; recovered actions show local log time. Invalid
or missing times are unavailable, and retained order is preserved on ties.
Live transcript and action entries remain bounded to the runtime instance.
Action recovery covers retained traced entries in the current session. Legacy
entries without a matching source identity have unavailable recovery.
Observation and history refresh never start flight, native media, PTT or Rio.

### APP-06 — Capabilities and support

| Combination | Required ownership / limit |
|---|---|
| Windows Frontend DCS observation | Passive status, diagnostics and history; no media, service startup or additional attachment through Status navigation |
| Windows Integration | Manages the DCS runtime and DCS push-to-talk with either provider |
| Native DCS with OpenAI or deterministic provider | Explicit client session; client media, Rio provider and Core cockpit authority remain separate |
| Native General/Training | Use Frontend on supported macOS and iOS hosts; Integration/Core absence is expected |
| Existing Windows local speech/legacy provider | Integration retains runtime-owned DCS PC media/PTT path |
| DCS actuation, HOTAS and VR | Windows capability and separate native qualification; unsupported hosts cannot simulate success |

Common portable behavior does not establish Windows endpoint security, DCS effects,
physical audio or VR correctness. Existing native/provider qualification limits
remain under [native behavior](native-client-voice-session.md),
[General](general-voice-chat.md) and [Training](radio-training.md). Shared iOS UI
does not grant local Integration administration. No remote administration or new
Windows independent native audio support is implied.

## Acceptance criteria and verification

| Requirement | Implementing-owner evidence |
|---|---|
| APP-01 | Missing/old/malformed Frontend configuration allocates no DCS runtime; duplicate launches activate the right app/target |
| APP-02 | Complete writer audit; concurrent UI/CLI/automatic stale edits reject; failed commit retains data; persisted/apply failure distinguished; secrets never copied/leaked |
| APP-03 | Supported migration and corrupt/newer input recovery preserve authoritative data and credential custody |
| APP-04 | Hide/Show, Frontend exit, explicit Quit, partial startup and shutdown failure preserve ownership |
| APP-05 | Lease expiry/disconnect/hide and cleanup failure remain bounded; conflicting tests cannot affect flight or applied VR |
| APP-06 | Verify shell ownership, observation and source health, and both Windows recovery actions. Status navigation stays passive. Existing native combinations and platform evidence requirements apply. |

The [IPC guide](../ipc/integration-admin.md#state-handoff-and-recovery) owns
snapshot/event/command-return races, bounded hydration and history recovery proof.
Documentation and contract checks establish definitions, not implementation or
physical qualification. Run the repository's declared documentation and local
validation commands before publication; implementing owners supply behavioral
and actual-peer evidence.

## Evidence and agent context

[GitHub #520](https://github.com/ryumiel/kiki/issues/520) records the baseline and
approval context. Source inspection of
[bootstrap](../../crates/kiki-desktop/src/bootstrap.rs),
[current settings](../../crates/kiki-runtime/src/settings.rs), and
[desktop composition](../../crates/kiki-desktop/src/main.rs) establishes the
single-host gap, not completion of this transition. The [delivery record](../roadmap/README.md#delivery-sequencing) distinguishes
the shipped A/B applications from the remaining platform qualification. Preserve the
[Activity boundary](../adr/activity-capability-and-client-boundaries.md) and
[provider boundary](../adr/conversation-provider-and-core-simulation.md).
The [contract registry](../../contracts/README.md) names unique field authorities;
this spec must not become a second schema or live delivery ledger.
