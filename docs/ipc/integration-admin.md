# Local Integration administration

## Scope and authority

The common adapter is implemented in
[kiki-api](../../crates/kiki-api/src/integration_admin/mod.rs). Product role
bootstrap, settings-domain binding and resource lifecycle remain the implementing
hosts' responsibility; the adapter alone does not start an Integration service.
Frontend and Integration share UI code through direct/local adapters; Integration
embeds the runtime and remains its authority. The
[application spec](../specs/application-roles-and-lifecycle.md) owns observable
settings/lifecycle/support; the
[decision](../adr/application-roles-and-local-administration.md) owns rationale.

[Administration schema](../../contracts/integration-admin.schema.json) owns JSON
envelopes and [profile](../../contracts/integration-admin-profile.json) owns exact
version, transport selection and finite budgets. The schema defines envelope
admission, not domain validation: resource documents must pass existing owning
settings/PTT/environment validators. Source-derived allowed fields and operations
must be reconciled with the detailed settings/operational map before admission.
No caller-selected path, arbitrary invocation, shell, Core action or provider
media is part of administration. Secret fields are never returned in documents.

The code-originated native UI handoff DTOs in
[client.rs](../../crates/kiki-desktop/src/client.rs) are a separate source authority
registered in [contracts](../../contracts/README.md). They carry the existing
ClientSnapshot through the [native observation bridge](#native-desktop-and-mobile-observation).
The legacy getter, client command responses, Core–Rio protocol and Rio native
wire protocol retain their existing shapes.

## Identity, trust and framing

Application identity, stable configuration target, administration process instance
and runtime instance/readiness are distinct. Persist a stable target identity per
resolved configuration root. The native adapter accepts only a committed
marker and matching administration credential bound to the current guarded
root. See [configuration identity admission and recovery](../specs/application-roles-and-lifecycle.md#app-03--safe-defaults-and-recoverability).
Every process incarnation is fresh. Revision exhaustion retires the affected
identity before another publication.

Use the profile's private per-user macOS Unix stream or Windows local named pipe.
Implementation must verify protected ancestors/ACLs and owner identity, local-only
admission, exclusive endpoint creation, safe stale-endpoint refusal/recovery and
identity-checked cleanup before claiming security. Do not delete an unproven stale
endpoint or fall back to TCP. Platform primary evidence and actual-peer security
tests are implementing-owner prerequisites, not established by schema tests.

This isolates other users and unintended browser clients; malicious same-user
processes and compromised accounts are excluded. Endpoint discovery is not trust;
private endpoint admission plus a separate Integration credential authorizes the
account, not an attested Frontend executable. Core tokens, Rio voice attachments
and provider credentials grant no administration. The credential remains in the
native adapter and protected owner storage, never web UI, history or diagnostics.

UTF-8 NDJSON contains one schema-valid object per LF-terminated frame. Enforce the
profile's byte cap including LF while receiving, before unbounded allocation;
reject malformed UTF-8/JSON, wrong direction, unknown members/operations and
oversize frames. Bound pending requests, frame/byte queues and timeouts using the
profile. Overflow retires the attachment and requires resynchronization; it cannot
back-pressure flight execution. Long work returns admission and observable state,
not an indefinitely pending request. No durable request deduplication is implied.

`operation_admitted` correlates the initiating request and returns an operation ID
bound to the admitted target/process/connection. The `operations` state domain
uses the schema's operation projection for snapshots and ordered complete change
notifications, with admitted/running/completed/failed state and per-resource
results. Retention uses the profile's per-attachment operation cap; reject admission
as busy rather than evicting unfinished work. Completed results may expire within
that volatile bound; loss/restart or unavailable observation makes absent outcomes
unknown. Operation IDs do not become replay keys. A lost admission reply is still
unknown and cannot cause automatic retry. After connection replacement, re-read
current state; no cross-attachment operation recovery guarantee is introduced.

The matched administration protocol is v5; update and restart Integration and
Frontend together. Windows audio choices carry the native WASAPI endpoint ID in
`saved_selection`. The choice ID and its generation scope UI interactions. Labels are
for display and can be shared by distinct endpoints. A saved Windows selection
puts the native ID in the runtime settings audio field. Changes to these fields
take effect after Integration restarts. Integration opens the saved output at
startup and the saved input on demand when it acquires microphone capture.
An unavailable endpoint leaves the selection in place. If the selected output
prevents startup, reconnect it or restore a known-good settings backup with
Integration stopped. You can also repair this setting offline. Stop all writers
to the affected settings root and run the matching `kiki-cli` as the same
Windows user with that exact Integration settings root. To explicitly select
System default, pass an empty argument from Windows Command Prompt (`cmd.exe`):

```cmd
kiki-cli config set --offline audio.output-device ""
```

To select a named output during recovery, pass the quoted name of an active
output that is unique among active outputs. This CLI field accepts legacy names
and the empty value. After startup, use Settings to select a specific replacement
and save its native WASAPI endpoint ID.

Legacy device name strings still resolve when the exact name identifies a single
endpoint among the active Windows endpoints in that direction. The match includes
endpoints without compatible stream formats when checking ambiguity. Opening
existing settings leaves legacy names in place. An explicit new Windows selection
saves an endpoint ID.
Back up the runtime settings before selecting Windows endpoint IDs if returning
to a build that only accepts device names. Restore that backup with both older
applications stopped before running the matched older builds.

Hello validates protocol/version, Frontend role, expected target and independent
authorization before state or mutation. Success binds fresh connection/process
identities, runtime readiness and supported capabilities. No downgrade decoder.
Reject mismatch before effects. Authentication success is not runtime readiness,
and a connected capability is not Activity permission. Errors are bounded and
sanitized; unsupported operation, unsupported host and temporary unavailability
remain distinguishable. Post-admission messages must match the bound identities;
pre-admission errors have no established connection identity.

## Mutation and configuration semantics

### Windows lifecycle command delivery

Windows Integration advertises `show`, `hide`, `quit` and `lifecycle_status`.
The [schema](../../contracts/integration-admin.schema.json) owns their envelopes
and lifecycle status fields. Every request retains the authenticated target,
administration instance and connection binding. Status is read-only and starts no
subscription, settings action or device. Show/Hide acknowledge observed native
presentation; Quit acknowledges admission to the existing exit continuation.
Repeated admitted Quit requests share that owner and its original cleanup deadline.
Lost acknowledgement is unknown and is never automatically replayed.

The CLI retains the process handle already verified for the connected Windows
pipe peer through authenticated hello. `hello_reply.retirement_event` advertises
one fresh per-target/per-administration-instance manual-reset event on Windows;
it is null on macOS. The owner creates it nonsignaled before publishing the pipe,
refuses existing objects, and uses a protected current-user-only owner/DACL. Its
name is `Local\kiki-retired-{target_id}-{instance_id}`. Only the existing desktop
cleanup owner publishes it after its successful runtime, settings and
administration retirement conjunction, or successful host retirement without a
runtime and without setup failure. Fencing, acknowledgement, endpoint retirement
and object destruction do not signal completion.

Before sending waiting Quit, the client recomputes the exact name from the
authenticated target/instance, opens and validates its security, and retains a
noninheritable `READ_CONTROL | SYNCHRONIZE` handle with no modify/reset capability.
Ordinary observing clients do not open the event. Runtime retains the writer after
listener retirement; observer handles preserve that exact object after server
exit. Replacement instances cannot satisfy an older observation. The current-user
DACL retains the existing trust boundary, not malicious-same-user attestation.

After known Quit acknowledgement, one absolute five-second deadline covers
attachment retirement and observation. Attachment closure is requested without
waiting for its receipt before observing. Success requires exact-process zero exit
and the retained event signaled before that deadline; sample the event after
observing process exit. Nonzero exit or exited-without-signal is terminal
unconfirmed failure. Lost acknowledgement stays unknown. Caller exit/timeout does
not cancel cleanup. There is no durable receipt, additional failure event or
administration-last reordering. [APP-04](../specs/application-roles-and-lifecycle.md#app-04--independent-lifetime)
owns the observable guarantee.

Status may be unavailable after endpoint retirement even while owned cleanup
continues or its failure is visible in the native window. Confirmed not-running
requires a valid existing protected identity, actual endpoint absence and a
noncreating nonblocking probe of the validated existing configuration lock, with
endpoint absence rechecked under that brief exclusion. Busy, missing or unsafe
custody evidence and discovery/authentication/query errors never mean not-running.
The probe releases immediately and never initializes storage. The
[CLI guide](../tools/integration-lifecycle-cli.md) owns user output and exit codes.

The [spec](../specs/application-roles-and-lifecycle.md#app-02--one-configuration-authority)
owns writer custody and revision admission. Each mutation supplies its current
resource revision. Owner serialization covers both validation and commit, including
automatic changes and CLI/headless writers. The Integration product endpoint
advertises read and lifecycle operations. It rejects settings updates,
credential writes and temporary lease mutations with `unsupported`. Historical
request and response schemas remain defined for protocol validation.

Aircraft settings requests and replies carry an explicit `resource_key` matching
`^[A-Za-z0-9][A-Za-z0-9_-]{0,63}$`. It is required only for
`aircraft_bindings`, including each commit result, and forbidden for the other
resources. The domain owner also requires a canonical catalog ID. It never
resolves the request to whichever aircraft becomes active later; each aircraft
has an independent revision and commit. Unknown/missing keys reject before effects.

The [configuration owner](../../crates/kiki-runtime/src/configuration.rs) supplies
the direct host boundary and independent resource admission. Its native
`ConfigurationDocument` tagged wrapper is an in-process/Tauri DTO; a local
administration adapter maps its value to the schema's plain `document`, retaining
resource identity and revision. It must not send native wrappers or private
storage metadata as a second wire protocol. Native commits include field-level
application results; the wire summary prioritizes apply-failed, restart-required,
applied, then not-applicable. Detailed application state uses the existing generic
snapshot/change projection, bound to committed resource revisions. Both hosts
must retain simultaneous failures and restart requirements.

The schema's resource documents are typed by existing domain owners:
[runtime Settings](../../crates/kiki-runtime/src/settings.rs),
[aircraft bindings](../../crates/kiki-runtime/src/ptt/aircraft_store.rs) and
[configuration registry](../../crates/kiki-core/src/config_registry.rs).
Environment documents contain the complete registered nonsecret key set (nullable values remove overrides); partial mutation documents reject instead of filling omitted fields. Secret
status/replacement/removal uses separate operations. Reject unknown fields, masked
placeholders and out-of-domain values with no partial commit to that resource.
Do not expose Rio's provider credential source through an Integration resource.

Results distinguish persisted revision from applied/restart-required/apply-failed
runtime state. A multi-resource result identifies committed, rejected and
unattempted resources; no cross-resource atomic transaction is promised. Failed
commit leaves prior committed bytes/revision intact. Read permission does not
confer arbitrary file access.

Request IDs correlate replies only. Timeout/disconnect after a mutation can mean
unknown outcome, not failure to execute. Never automatically replay settings,
Quit, restart or lease acquisition after reconnect. A fresh read may reconcile
current state but cannot attribute a commit merely because values match.
Explicit user action is required to retry an unresolved effect.

### Integration product administration

On macOS the host binds the protected endpoint at
`<root>/runtime/integration-admin/integration.sock` before admitting flight or
editable repair. A shorter protected `KIKI_DATA_DIR` is required when the
native socket pathname exceeds its limit. On Windows the named-pipe endpoint is
derived from the protected Integration root and bound before runtime startup.
Both platforms use that root for the identity and writer lock. Development
and installed contexts select distinct Integration targets. Diagnostic and
session destinations can move independently of the target. See the
[app data settings](../getting-started.md#app-data-directories) for operator
configuration. Linux uses local Integration settings and root custody.

Clients can hydrate `configuration_application` together with `operations`
through the existing snapshot protocol. The application domain starts with a
current empty collection and forwards revisioned, per-field application
results from the configuration owner. It contains no settings documents or
credentials. Direct Integration settings and repair use the configuration
owner's revision and credential checks. Frontend uses a passive observation
attachment for the selected local Integration.

## State handoff and recovery

Backend owners remain authoritative; Zustand stores are shared UI projections.
Each application has one subscription coordinator per source, independent of view
mounts. Separate processes do not share store memory. Native and Integration
sources never share authority or lifetime. The native identity distinguishes
worker instance from Rio attachment; an attachment replacement retires old Rio
callbacks even when the worker survives. Runtime replacement retires corresponding
Integration domain state without pretending the administration process restarted.

1. Retire previous subscriptions and mark projections stale. Install the new
   local listener before requesting source subscription admission.
2. Source registers delivery and acknowledges subscription-ready bound to the
   source/target, instance, connection and subscription. Only then fetch snapshots.
   Acknowledgement is observation, never Connect/Start or device preparation.
3. Snapshot/change publication shares a serialized owner revision per state domain.
   The snapshot is current at revision R; complete change notifications have
   higher revisions. Existing independent getters are not a global atomic snapshot.
   Local callback generation is not comparable source ordering.
4. Buffer within the profile's hydration frame/byte caps. Apply the snapshot then
   only compatible revisions newer than R. Reject retired identity, wrong domain,
   old/equal revisions and old-source command-return state. Command acknowledgement
   and state application are independent; delayed successful commands cannot
   overwrite newer state merely because their reply arrived last.
5. Native worker bridges every UI-relevant accepted async mutation at this owner
   boundary. Change-triggered full-state notifications suffice; field diffs are
   not required. Unversioned events or returned state are invalidation only and
   must trigger a query rather than replace state.
6. Coalesce invalidations with one query pending. An invalidation during the query
   marks dirty and causes a subsequent refresh. The profile bounds consecutive
   refreshes and minimum interval. Continued churn or failure becomes visibly
   stale/unavailable until explicit Retry or a fresh connection, never an endless
   query loop. Gaps/overflow/unexpected epochs retire hydration and require fresh
   snapshots. Remove normal native full-state polling only after bridge coverage
   and race/recovery tests establish correctness.

Reconnect/resume reauthorizes the current target and hydrates observation only.
It cannot replay commands, start native media, select another Activity, or restart
the runtime. Existing native Connect/Start/PTT admission remains separate under
[native behavior](../specs/native-client-voice-session.md). iOS shared state does
not imply local Integration administration.

### Frontend DCS observation on macOS and Windows

The product owner publishes the `dcs_observation` domain through the same
revision owner as settings. It carries runtime readiness, focused status,
flight, comms, audio, process, PTT and callability data, plus bounded activity
and raw telemetry. The initial domain exists when the runtime is unavailable.
A replacement retires the old runtime identity. The owner coalesces existing
runtime event notifications into complete observations and omits raw telemetry
when it exceeds the observation budget. It assembles live transcript deltas by
speaker before retaining whole entries. An empty final keeps the accumulated
text. Oversize messages retain a bounded prefix with an ellipsis.

The optional `observations` map identifies the current or most recently
interrupted collection session for each DCS source. A ready session starts
with an empty `last` map. Its keys distinguish `sample`, `reference`, `chunk`,
`frame`, `radio` and `memory_record`. Each receipt has a Core Unix time in
milliseconds and optional producer `game_time`. A frame receipt requires all
eleven chunks. The last chunk retains its own capture time. The assembled
frame reports only the time components on which all its chunks agree.
Changes to receipts, path readiness and gaps refresh the desktop observation
even during an otherwise idle interval. The radio path can be ready throughout
a silent interval.
Local receiver closure or owner/registration loss sets `interrupted_at_ms`.
DCS-BIOS address omissions in delta packets do not establish loss.

The authenticated Core `GET /v1/debug/metrics` includes the session histories
in `observations` and current BIOS byte coverage in `bios_observed_ranges`.
Session history keeps the last 16 replaced sessions per source and the last
128 sequence-gap changes per session, with omission counters. Gap ranges are
inclusive and belong to a single registration. Core wall time timestamps
observations and the monotonic clock measures interruption duration through
recovery. Missing traffic after the highest observed sequence and during an
interruption has unknown cardinality. Histories start empty after Core restart.

The `history` operation accepts `radio`, `transcript` and `actions` as source
selectors. Radio returns the latest retained page for the current mission
with the existing Core instance and radio record IDs as the entry identity.
Coverage is unknown or truncated for that lookup and the reply carries no
pagination token. The actions query reads a bounded tail from the current session's held log
descriptor. It reconciles traced tool events with live outcomes using trace,
intent and outcome together. It reports unknown or truncated coverage and
omits records without that identity. Legacy transcript recovery reports
unavailable.

`observe_frontend_dcs` starts one native observation with the committed selected
target from Frontend preferences. Its channel sends one small notification
until `read_frontend_dcs` reads the latest pending state and history. The
Frontend keeps at most one read outstanding. A `state` message carries
status, runtime identity and the current projection. A `history` message carries the
runtime, Core and mission identities captured for the lookup. The native
bridge and UI discard mismatched results. The window must prove its current
document identity before starting or stopping an observation. `stop_frontend_dcs` retires its
attempt. Replacement, target selection, document retirement and Quit fence
earlier callbacks. The native bridge only uses snapshot, subscription and
history requests. Settings and leases use the independent settings path.

### Native desktop and mobile observation

The native snapshot owner publishes an atomic view of the selected client
worker. The main document creates one random document ID per realm and installs
a DOM listener for `native-state-dirty` before calling
`subscribe_native_state({ documentId })`. Native verifies the active main
document before admission. The acknowledgement binds the selected
target, worker, Rio attachment (if authorized), connection and subscription.
`read_native_state({ documentId, subscriptionId })` returns a snapshot and revision under
that identity. The DOM event detail carries the existing typed invalidation; the listener receives unordered hints. An identity change
retires the current observation, including any delayed reads. A hint can
name the replacement source with the old subscription ID to tell the
coordinator to retire it and subscribe again. The connection ID also changes
when a watch coalesces an attach and detach and the attachment ID returns to
null. Commands keep their existing return values, which ClientView treats as
acknowledgements.

The target ID is opaque and process-local to the native configuration owner.
It identifies a validated configured destination, with a separate ID for
the unconfigured state. Selecting A, then B, then A reuses A's target ID
within the same process. The worker, accepted Rio attachment, connection
and subscription identities are fresh, so callbacks from the first A
cannot update the second A. Process restart retires all native identities.
Integration administration has its own persisted target identity.

Native publication coalesces state writes and permits one outstanding hint
between reads. The coordinator keeps one read pending and remembers an
invalidation during that read. It uses the refresh count and interval in the
profile. Hiding the document or leaving the conversation view pauses
observation. On iOS, a visible conversation document starts or resumes
observation on launch, reload or foreground return even without DOM focus.
On desktop, window blur also pauses observation. Window focus or a return
from a hidden document can resume it. Held push-to-talk release on blur
is independent of observation eligibility. The view keeps its transcript
reading position while controls await fresh state. Retry and focus share a
pending start. A successor waits for in-flight Connect,
`unsubscribe_native_state({ documentId, subscriptionId })` completion and actual DOM
listener removal. Each attempt captures its document ID for all commands and
callbacks. A committed replacement retires its former native observation; stale
reads and cleanup cannot affect the successor. A persisted pagehide parks the
realm, and a persisted restore reloads once to obtain a fresh document.
Same-document navigation retains the ID. If removal fails, the view reports unavailability and
blocks another listener until the app restarts. These operations neither
connect to Rio nor acquire media. Deterministic coordinator tests do not establish
platform WebView delivery or navigation ordering; those require runtime proof.

### History is not current state

Preserve existing transcript/action IDs and query owners; deduplicate repeated
entries by those IDs, not latest-value coalescing. Bounded live buffers and
available persisted history identify retained range and completeness for the
requested range, truncation, unavailability or unknown coverage. Empty results do
not prove no activity. A state snapshot cannot restore expired history or prove
unobserved mutation outcomes. No durable replay service, event-sourcing system,
cross-restart request ledger or distributed coordination is required.

## Temporary resources and lifecycle

Administration v5 requires matched Integration and Frontend builds. Older and
future hellos are rejected with `version_mismatch` before admission. A v5
client rejects a hello reply from a different version.
Windows transport and backend consumers must repeat their applicable acceptance
against the current boundary in [#526](https://github.com/ryumiel/kiki/issues/526)
and [#589](https://github.com/ryumiel/kiki/issues/589).

Lease and choices requests are explicit and bound to the connected target,
instance, connection and subscription. The server captures an internal admission
and fences the reply, including errors, if it retires before delivery.
Acquisition and revocation acknowledgments are independent of startup and
cleanup. Read retained private results with the scoped lease read, using the
existing profile refresh interval. Capability discovery remains available when
native adapters are absent. An absent or foreign lease ID returns the same
sanitized `unavailable` result.

On Windows, the audio choices provider reads active WASAPI capture and render
endpoints in Integration. It reports the concrete default for each direction.
Process-local choice IDs and generations bind temporary selections to an exact
endpoint and current inventory. On acquisition, Integration re-enumerates and
uses the resolved native handle. A stale generation is rejected, and a missing
or ambiguous endpoint is unavailable. Equal labels can identify distinct
native endpoints. Legacy saved names require a unique native match and retain
their existing storage format. A failed or over-budget query returns unavailable
for that category. Frontend uses the scoped reply from Integration for its list.

The Windows sample provider embeds the existing Ara, Eve, Leo, Rex and Sal Opus
assets in the runtime binary. Its process-bound catalog selections do not depend
on the current directory or loose asset lookup. Unknown, stale or invalid sample
choices fail visibly. The retained native worker decodes and fallibly resamples
the complete asset, with bounded backpressure rather than sample truncation.
Lease renewal/expiry retains the existing profile budgets, independent of asset
duration.

Playback uses an isolated tagged feed on the committed matching output generation.
The existing audio claim gate admits compatible contributions, fences sample versus
incumbent replacement even across different endpoints, and keeps actual conflicts
busy. A different or unopened selected output uses the same mixer implementation
with lease-owned native custody. Cancellation never flushes a lane or stops a
shared flight stream. Success follows complete mixer consumption and a subsequent
callback removal acknowledgment; native error or retirement before that boundary
cannot become success. Callback destruction can confirm removal but cannot invent
successful playback. Already submitted hardware audio is not retractable and may
remain briefly audible. The active claim survives cleanup observation timeout and
is released only after contribution/native retirement and the blocking-worker join.
Uncertainty remains visible through the existing incomplete-cleanup health while
the retained claim continues blocking aliases; no timeout resets the claim.

The Windows microphone-test adapter consumes an explicit input selection from
that inventory. It repeats resolution and admission in its retained native worker
before opening the input, and owns a separate CPAL stream through release and
worker join. Its callback computes RMS and peak across the interleaved input
samples, clamps finite amplitudes to full scale, and retains only scalar levels.
Non-finite input and native stream errors fail the test. Private lease status
publishes the latest callback measurement at most once per profile refresh
interval; no microphone media is carried over administration. Missing callback
progress for the profile attachment timeout fails rather than repeating a stale
level. This timeout detects a stalled stream; it does not limit test duration.
The test otherwise follows explicit Stop and the existing lease bounds. Its
cleanup never stops flight capture, changes PTT, or feeds ASR or Rio.

Lease calls are subject to the profile's renewal, acquisition and cleanup
bounds. Runtime admission checks
conflicting normal flight/native media and returns busy rather than suspending it.
Dismissal/hide, cancel, disconnect, expiry or Quit revokes the lease. Cleanup
releases only leased resources; unconfirmed cleanup quarantines them. Applied VR
settings and ordinary flight resources are independent.

The common settings owner passes a cloneable native activation fence to each
adapter's startup. Queued or blocking work retains that fence until the actual
activation/publication step. Revocation closes it synchronously; renewal updates
its deadline without reopening expired or terminal work. A successful result
also closes activation before cleanup. Allocation, queue waits and retirement
remain outside the short activation critical section. Startup and cleanup
workers remain owned through observation timeout, including late native results.
For WASAPI through CPAL, `play()` submits a private backend command. The fence
orders this submission against revocation; it cannot retract an accepted command
or observe the later native start. An already submitted command may execute
after revocation. The adapter keeps the stream and endpoint claim through actual
release and worker join. Submission alone is never running/success/cleanup proof.
An adapter that owns its command consumer carries the fence to actual resource
publication instead of fencing only its enqueue.

The Windows Integration preview owner validates the complete canonical VR draft
against the configuration field rules and rejects unknown nested fields. It
maps the draft to the standalone compositor configuration and starts the
packaged renderer with lease-owned input and acknowledgement files. It never
opens production shared memory. Status reports the matching draft as rendered
after the renderer acknowledges drawing it. Integration retains the child and
Windows job until both confirm retirement. Neither a failed terminate or wait,
nor loss of the settings observer, releases that custody.

The separate `vr_headset_demo` kind captures the same complete immutable draft
but contributes built-in sample widgets to the current applied VR worker. Its
`published` progress reports a committed production frame, not display visibility.
Each operation pins that worker; cleanup never resolves or removes a successor.
The lease fence surrounds every demo-bearing layout commit, including ticks and
ordinary updates. An ordinary-only commit confirms removal; occupied SHM slots
retain cleanup work for retry, including during Quit. Ordinary widget state and
applied settings are never saved, reset or restored by this action. Admission
requires an existing enabled worker, available atlas/placement capacity and the
applied cylinder radius. See [APP-05](../specs/application-roles-and-lifecycle.md#app-05--temporary-settings-actions)
for the user-facing behavior and availability constraints.

Integration supplies the gamepad category from its flight input loop. Choice
IDs identify connections in that runtime, and a changed inventory invalidates
selections from the earlier generation. Controllers with indistinguishable
stored binding identities are unavailable. Acquisition resolves the selection
again on the input owner before attaching the observer. A press follows flight
routing and is offered to the observer through a bounded one-shot handoff.

The Windows WGI input owner offers only physical buttons and hat directions to
Settings capture. Analog-axis-derived mapped presses, including analog triggers,
follow ordinary flight routing but do not consume the observer. Capture continues
under the same lease after ignored input. Native provenance is retained through
gilrs D-pad conversion, including a direction press queued behind a release;
the mapped name and final synthesized code alone do not establish eligibility.
The existing filter order and mapped state updates remain intact. This rule
changes neither the candidate payload nor persisted bindings or release routing.

On Windows, controller choices use the joystick OEM name registered for the
reported vendor/product pair, with the backend name as fallback. The label is
display metadata. Selection still resolves the connection ID, and captured
bindings retain the existing backend identity. Matching labels receive a
visible ordinal in the picker.

Binding status carries the selected connection's candidate for the initiating
aircraft, slot, draft and expected revision. The same owner removes the
observer and confirms removal. Cleanup uncertainty remains visible through
choices health after session retirement. Disconnect or runtime replacement
retires the observer even if the backend later reuses a controller slot.

The binding observer carries this fence through the input command queue and
checks it on the input owner when installing the observer. A revoked Arm cannot
install after an earlier Remove, even if Arm was still waiting for queue space.
Ordinary button routing and removal acknowledgements retain their existing path.

Integration registers each settings view generation with its local settings
owner. Temporary actions are bound to that admission. Retiring a view fences
and cleans up device work. Frontend has a separate visible presentation grant
for updating its selected local observation target.

The main window emits `settings-presentation-visibility` after successful
show or hide. On macOS, AppKit application hide and unhide feed the same
visibility state, including the application menu's Hide action. A hide retires
the native view before publication. React subscribes to the event before
calling `get_settings_presentation_visibility` and applies only increasing
revisions. Each newly visible settings or source-selection presentation gets
a fresh generation. The open commands carry `presentationRevision`, which
must match native visibility at admission and before they return a session
or selection grant. The Frontend grant authorizes explicit target selection.

Show observes/activates; window close hides; explicit user-initiated authorized
Quit stops only Integration-owned resources. The
[lifecycle requirements](../specs/application-roles-and-lifecycle.md#app-04--independent-lifetime)
govern partial startup and shutdown errors. Transport loss never implies Quit.

## Verification and implementation boundary

The schema/profile tests in
[validate-integration-admin-contract.cjs](../../scripts/contracts/validate-integration-admin-contract.cjs)
run through Rio's existing contract validator. Native type exports use the
existing ts-rs pipeline; generated bindings are definitions, not emitted events.
These checks establish envelope structure and bounds, not runtime admission.

Implementing owners must exercise wrong user/auth/target/version, old-source
snapshot/event/command-return races, subscription startup gaps, runtime/Rio
replacement, hydration overflow, dirty-during-query invalidation, bounded churn,
unknown mutation outcomes and visible history gaps through actual peers. They must
audit all writers/native mutation sites and prove observation opens no media.
Windows/physical-device behavior requires separate platform evidence. The
[desktop roadmap](../roadmap/desktop-ui-and-api-surface-reorganization.md) remains
separate; this contract does not complete its UI redesign or retire legacy events.

## Common adapter and reproducible macOS proof

`kiki_api::integration_admin` supplies schema-validated requests/replies, a
`ProjectionOwner`, `AdminOwner` domain injection, `AdminServer`, and `AdminClient`.
The registered schema/profile remain the wire authority; domain owners still
validate resource documents and execute effects. A server supports only declared
domain capabilities plus its subscription/snapshot operations. Unsupported
settings, credential, device or lifecycle operations return `unsupported`.
Observation calls no domain mutation and starts no media/runtime resources.

The native host supplies a stable target ID and an independent `Credential` from
its protected storage. `Endpoint::new` requires an existing absolute owner-only
directory with protected root/owner ancestors; it does not choose or create a
configuration root. Directory traversal uses no-follow descriptors, checks UID
and write permissions, and inspects Darwin extended ACLs. The conservative ACL
policy accepts absent or deny-only ACLs and rejects every allow entry. Failed
security lookups fail closed. Both ends check OS peer credentials. Bind refuses
any existing endpoint; automatic stale-socket deletion is deliberately absent.
Cleanup uses the captured directory and socket identity. On Windows the adapter
checks the held root, protected named pipe and peer process SID. Native open
absence permits a writer attempt; busy and failed negotiation do not. Both
platforms require confirmed retirement before releasing owner custody. Portable
schema tests alone do not establish native security.

The transport reads bounded UTF-8 NDJSON before parsing, validates direction and
unknown members, and bounds pending work plus frame/byte queues. Each attachment
has one client coordinator. `AdminClient::connect` returns after authorization;
its observation starts `Hydrating` and becomes `Current` only after subscription
readiness and complete requested-domain hydration. `attachment()` exposes the
validated hello reply as attachment-time facts, not a live runtime guarantee.
The coordinator buffers owner revisions, rejects retired identities, coalesces
invalidations and preserves a dirty signal during refresh. Failed or exhausted
recovery stays stale; overflow/disconnect retires the attachment. A new explicit
connection performs observation only. No command retry/reconnect is implicit.
Mutation timeouts, partial writes and lost responses return `OutcomeUnknown`.
A delayed command reply never becomes projection state. History replies retain
their IDs/range/availability; the observation's history gap stays conservative.

Hosts publish every complete domain change through the same `ProjectionOwner`
used for snapshot capture. Runtime IDs must be fresh: a retired runtime cannot
publish a delayed callback. Revision or bounded epoch-bookkeeping exhaustion
retires the owner; construct a fresh owner with a new administration incarnation
rather than wrapping a revision. Domain admission/application and snapshot
acquisition may be asynchronous, but publication ordering stays with this owner.
Connection/subscription retirement callbacks let domain owners fence leases
before their bounded cleanup; they must not stop unrelated flight resources.
The server has an implementation guard of eight concurrent attachments, separate
from the profile's per-attachment budgets.

Run the actual process proof on macOS:

```sh
cargo test --locked -p kiki-api --test integration_admin_process -- --nocapture
```

The tests spawn `kiki-integration-peer`, print distinct parent/child process IDs,
and use the same production client, server, schema, framing, authorization and
projection owner. The injected peer substitutes device effects only. Scenarios
cover events before/during/after snapshot capture, delayed snapshots/command
responses, retired runtime callbacks, source restart, subscription failure,
dirty-during-query refresh, bounded failed recovery/churn, hydration/outbound
overflow, malformed/oversize frames, wrong target/auth/version, permissive
permissions/ACLs, symlink roots, stale endpoint refusal, unknown capability,
unavailable target, request timeout, peer exit and interrupted response after
request effects, no replay on reconnect, and explicitly unknown history coverage.
Focused library tests additionally exercise inode-checked cleanup, revision
exhaustion, fragmented framing and conditional schema admission.

For a manual device-free peer, create a private directory under a protected
account path, store a separate owner-only `credential` file there, then run:

```sh
cargo run --locked -p kiki-api --bin kiki-integration-peer -- /absolute/private/root normal
```

This development executable uses target `test-target`, publishes a `devices`
domain, and advertises substitute `show`/`history` operations. It is not a
production runtime host or a second protocol. Its test fault modes are internal
command-line fixture selection, never wire operations. Product settings and
lease owners must supply their own admitted implementations.

This proof exercises same-user macOS processes. It does not launch a second OS
account, attest a Frontend executable, qualify Windows, or prove physical-device
behavior. The UID gate is implemented with Tokio's
[peer credential API](https://docs.rs/tokio/1.49.0/tokio/net/struct.UnixStream.html#method.peer_cred);
Darwin ACL handling follows the SDK and Apple's
[ACL retrieval](https://github.com/apple-oss-distributions/Libc/blob/main/posix1e/acl_file.c)
and [entry iteration](https://github.com/apple-oss-distributions/Libc/blob/main/posix1e/acl_entry.c)
implementations. A second-user execution test remains a platform coverage gap.
