# Remote client transport

## Scope and authority

The Mac Rust/Tauri client can attach to Rio over a TCP byte stream carrying the
unchanged native-client v2 NDJSON protocol. This guide owns network setup and
access. The [message schema](../../contracts/native-client.schema.json) owns
messages; the [shared profile](../../contracts/native-client-v2.json) owns version,
audio and wire limits. Its transport/path fields apply only to Unix. The
[remote binding metadata](../../contracts/remote-client-v2.json) references that
profile and owns TCP defaults and trust declarations. The
[shared lifecycle guide](native-client.md) owns ordering, admission, accounting,
deadlines and bounded delivery. The [remote spec](../specs/remote-client-voice-session.md)
owns behavior and remaining physical qualification.

## Access and configuration

TCP is plaintext with no peer authentication or encryption. A configured
address identifies a destination, not an authenticated Host. Matching version
and mode prove compatibility only. Unix filesystem ownership, permissions and
ACL checks do not apply to TCP. Use trusted loopback, or explicitly opt into a
specific address on an operator-managed trusted LAN. No public-network
hardening, discovery, pairing, account, certificate or managed VPN service is
provided. Users manage any VPN/Tailscale access themselves; it is unqualified.

The complete selector rules live in Rio's
[endpoint selector](../../rio/src/transport/remote-endpoint.ts) and
[composition selector](../../rio/src/transport/native-source.ts); the client's
[endpoint parser](../../crates/kiki-desktop/src/client_endpoint.rs) owns destination
syntax. This setup uses the following subset:

- Rio accepts `RIO_CLIENT_TRANSPORT=unix|tcp`; absence preserves Unix.
  Explicit transport settings require `RIO_CLOUD_SOURCE=native_client`.
- TCP defaults to `RIO_REMOTE_LISTEN=127.0.0.1:7202`. Use numeric IPv4 or bracketed
  IPv6 with a nonzero port. A specific nonloopback bind additionally requires
  `RIO_REMOTE_ALLOW_LAN=1`; this opt-in does not authenticate LAN peers.
- Rio rejects empty/unknown transport, DNS names, malformed/zero ports, wildcard
  binds (even with opt-in), remote settings with Unix, and invalid opt-in values.
  These checks precede provider or endpoint allocation. Occupied binds fail.
- Omit `KIKI_RIO_CLIENT_ENDPOINT` to preserve Unix, or set a numeric destination
  such as `tcp://127.0.0.1:7202` or `tcp://[::1]:7202`. Empty values, DNS,
  credentials, paths, queries and fragments are invalid. Failed TCP never falls
  back to Unix. Connection attempts are bounded by the client endpoint owner.

Select exactly one listener per Rio process. TCP does not also expose or modify
the Unix socket. Both transports feed the same gateway/session and admit one
owning client; a competing client receives busy without displacing that owner.
Rio selects DCS, General or Training at startup. Client controls cannot change it.

## iOS platform and audio configuration

The existing Tauri client targets iOS 26.0 or later and builds with the selected
Xcode iPhoneOS/iPhoneSimulator SDK. Missing SDK/compiler inputs are build errors.
Its mobile entry allocates no desktop runtime services.
Connect/Recover accepts a numeric TCP endpoint, saves configuration and creates
a fresh idle attachment; it never issues Start. Invalid endpoints leave the
current attachment untouched. Capture begins only after acknowledged PTT.
Native input conversion retains history through release; playback advances only
for contiguous AVAudioPlayerNode `dataPlayedBack` completions. Native lifecycle
observers silence media before requesting urgent worker retirement. Foreground
return and permission restoration do not restore old authority.

The initial physical qualification uses the built-in iPhone microphone and
speaker with a Mac Rio Host on the same trusted LAN. Historical preparation used
Apple Silicon macOS 26.6.2 and Xcode 26.6; the paired iPhone18,3 reported iOS
26.6.1 (23G83) and was unavailable. That was a preparation blocker, not a physical
qualification result.

Qualification uses Apple Silicon macOS 26.6.2 (25G83) and Xcode 27.1
(27A9275). The original iPhone 17 (iPhone18,3) pair ran iOS 27.0.1 (24A446)
with Developer Mode enabled. The first signed Xcode 27 build installed, but its
startup terminated with UIKit's no-scene-lifecycle SIGTRAP before any voice or LAN
acceptance. The scene-compatible replacement launched and remained running on
this physical pair. A device screenshot showed Rio client in Unknown/Disconnected
state, an empty transcript and disabled Start/PTT, without automatic attachment.
At that preparation checkpoint only startup was exercised. Subsequent focused
permission and human General results are recorded below; the complete physical
acceptance matrix remains open. A replacement iPhone 12 mini (iPhone13,1) on
that same iOS build is now selected and verified wired with Developer Mode.
The replacement now has its own signed `3b117cb2` General, continuous Fallon,
silent lifecycle and idle permission results in the
[current physical record](#current-physical-ios-record-2026-10-26). These do not
transfer results from the iPhone 17 or complete the remaining physical matrix.
Startup, build, signing and installation evidence is separate from physical voice
qualification.

## iOS build, install and run

Use a full Xcode installation selected by `xcode-select`, its iOS SDK and an
installed iOS 26+ Simulator runtime, XcodeGen and CocoaPods. Xcode 27 builds
require the existing Swift bridge dependency's patched resolution in
[Cargo.lock](../../Cargo.lock): it selects the cross-compilation target and
SwiftPM output layout compatible with that toolchain. No manual SwiftPM SDK
overrides are needed. Use the coordinated Rust and frontend Tauri versions in
[the crate manifest](../../crates/kiki-desktop/Cargo.toml), [Cargo.lock](../../Cargo.lock)
and [the desktop package](../../desktop/package.json) together.
For physical installation, accept the applicable Developer Program terms and
ensure the selected device is included in the provisioning profile. Signing or
installation alone is not functional qualification.

The [iOS property list](../../crates/kiki-desktop/Info.ios.plist) adopts UIKit's
scene lifecycle with multiple scenes disabled. The compatible Tao runtime
provides its scene delegate for this single-scene configuration; enabling
multiple windows is not a workaround. The existing native media owner observes
scene deactivation as well as application resignation/background, so losing
foreground authority still retires media and requires explicit recovery.

When Xcode 27 SwiftPM internalizes `@_cdecl` exports, that dependency's export
repair requires `llvm-objcopy` from the active Rust toolchain's `llvm-tools`
component. This can affect optimized builds. Install the component for the
active toolchain before building a configuration that needs the repair:

```bash
rustup component add llvm-tools
```

If the build warns that `llvm-objcopy` is missing and exports remain internalized,
resolve that prerequisite before relying on the resulting linkage. The observed
signed Debug build under Xcode 27.1 passed without the component and emitted no
internalization warning; that result does not establish the prerequisites for
optimized builds. The [dependency build implementation](https://docs.rs/crate/swift-rs/1.0.8/source/src-rs/build.rs)
owns export detection and repair.

Repository, desktop and Rio npm dependencies and Rust targets
`aarch64-apple-ios` and `aarch64-apple-ios-sim` must already be installed. No new iOS plugin or provider
credential belongs in the app. The Tauri-generated Apple project scaffolding is
checked in under `crates/kiki-desktop/gen/apple`. From the repository root, build
the packaged simulator app:

```bash
npm exec --prefix desktop -- tauri ios build --debug --target aarch64-sim --ci
```

The iOS configuration merges `crates/kiki-desktop/tauri.ios.conf.json`; the native
bridge is compiled by `build.rs` using the selected Swift compiler. Generated
project metadata under `crates/kiki-desktop/gen/apple` stays aligned with the
checked-in configuration; its `build/` and `Externals/` outputs are ignored.
Change media implementation in Swift under `ios/` and Rust under `src/`.
If scaffolding must be recreated, use `npm exec --prefix desktop -- tauri ios init
--skip-targets-install`, then review its tracked changes before building.

With a chosen simulator booted, install the resulting app and launch it.
Simulator capture also requires macOS microphone permission for Simulator or
SimulatorTrampoline, independently of the simulated iOS app permission. Resolve
that Host prompt before holding PTT; confirm Simulator I/O uses the intended Mac
input/output routes and avoid overlapping native audio harness runs.

Install and launch:

```bash
xcrun simctl install booted crates/kiki-desktop/gen/apple/build/arm64-sim/Kiki.app
xcrun simctl launch booted com.kiki.desktop
```

For a physical device, enable Developer Mode, pair/trust the Mac and select a
valid development team and provisioning identity in the generated Xcode project.
Use `npm exec --prefix desktop -- tauri ios dev --open` to open that project,
select the physical target, then build/run from Xcode. Signing and installation
are operator prerequisites; simulator builds do not prove either. Packaged
builds use bundled frontend assets and do not need a frontend dev server.

Start Rio on the Mac using the General or Training command below. On the phone,
enter `tcp://` plus the Mac's numeric LAN address and port, then Connect/Recover.
The simulator can use the Mac's loopback endpoint. DNS, unspecified addresses,
Unix paths, credentials and URL suffixes are rejected before replacement. A
saved endpoint alone does not connect on launch. Confirm Rio's mode and device
readiness, grant microphone/local-network permission when requested, explicitly
Start, hold PTT while speaking, release and await playback; End returns idle.
The first route is the system built-in microphone/speaker; iOS Settings presents
system routes rather than desktop device selection. The app requests no
background audio entitlement. Background/lock/route loss retires media; return
foreground and use Connect/Recover and Start to create fresh authority.

### Passive audio status

Expand **Audio status** in the normal Rio client to see the latest native
metadata. It updates automatically even while collapsed. It has no refresh,
route-selection or audio-test control. Opening it does not Connect, activate an
audio session, ask permission, create an engine/node, install a tap, retain PCM,
play output or contact Rio/providers. Desktop and other non-iOS builds report
that this observation is unsupported.

Routes are the system-reported port types, without device names or hardware IDs.
They may describe limited/inactive-session state. **Not activated by Kiki** means
Kiki has made no activation request; **Active requested** records its last
successful request, not independent proof the system session remains active.
Interruption/reset changes that observation to Interrupted/Unknown. Category,
mode and output volume are current system reports, not acoustic audibility proof.
Before an owned graph exists, Engine is Uninitialized and running/VP/mute/AGC
values are Unknown. Native mute/AGC reads also remain Unknown if the retained
unit does not return a successful, correctly sized 0/1 scalar. Retired owners
expose no prior graph flags. VP input mute is
distinct from application input mute and is not hardware-off; uplink AGC enabled
is a processing-state flag, not measured gain or recognition quality.

The local [Rust DTO](../../crates/kiki-desktop/src/audio_status.rs) owns
`AudioStatusSnapshot`; its TypeScript mirror is generated by ts-rs. The passive
`get_audio_status` command returns the latest observation, and
`audio-status-changed` carries automatic changes. Neither is a Rio wire message
or a media readiness/admission signal. The app-lifetime Swift observer collects
an initial snapshot, observes output-volume KVO plus route, lifecycle,
interruption, reset and engine notifications, and receives app-owned transitions.
Foreign getters run outside owner locks on main/owner serialization, using only
nodes already retained by an admitted graph. Before main dispatch, a small lock
reduces ingress into one queued drain with constant-size latest owner/lifecycle
facts; critical invalidation survives a burst even if its final state is active.
Only one owner snapshot is in flight. One observer-owned deadline timer is
rearmed/disarmed across reads instead of retaining one cancelled timeout item per
snapshot. Its two-second deadline reports Unavailable without changing media
policy/readiness or retrying blocked reads. Old-arm/lifetime ticks are fenced by
source identity and the current due time. Publication eligibility is rechecked
after metadata collection and encoding, immediately before forwarding; the
pure captured owner generation/fault state and ingress eligibility share the
final commit point under owner-then-ingress locking. No foreign getter or
callback runs under those locks; both are released before delivery. This also
rejects a revoked owner paused between unlock and observer notification. Later
invalidation is a subsequent observation. Retirement signals observation
invalidation immediately after its media generation/fault commit and owner-lock release, before foreign stop/cleanup
can block. Old owner/revision work is discarded, and paused/error observations
clear values. Stop removes notification/KVO sources,
cancels the timer and rejects already delivered callbacks from the old lifetime.

The panel subscribes before reading the initial cache, rejects older initial
replies/events, clears data while hidden or unavailable, resubscribes on
foreground/focus and disposes listeners on unmount. The displayed observation
time changes with snapshots, not a per-second audio poll. Pure native/Rust/UI
checks cover uninitialized state, bounded decoding, retirement, ordering and
cleanup without starting audio. The native observer mode drives the production
orchestration with compile-time-only scheduling, registration and system-metadata
substitutes and captures actual encoded callback publications. It checks blocked
burst ingress, latest/sticky facts, detach/retirement fences, timer reuse/late ticks,
timeout/late-completion recovery and source cleanup. Commit-race cases inject
detach, retirement, interruption and stop during system metadata reads and after
encoding, and check callback reentry without a held eligibility lock. An actual
retirement-path case holds both the foreign-stop boundary and the pre-notification
interval after owner unlock, rejects the previously captured current snapshot
while held, then checks one cleanup and fresh retired metadata. Callback reentry
uses actual retirement to exercise release of both owner and ingress locks.
These are deterministic orchestration checks, not actual OS/KVO delivery or physical DSP qualification.
The optional `testAudioStatusIdleObservationAndForegroundResync` driver opens the panel on a
fresh disconnected app and checks returned panel state after foreground with
Start/PTT disabled; execute it only against the matching packaged app. Retained
labels alone do not prove a fresh native emission; separate JS tests establish
resubscription/ordering logic. The driver performs no Connect or audio and does
not qualify DSP or physical voice.

### Native XCUITest driver

The standalone `KikiClientUITests` scheme builds only the XCTest runner. It has
no app target dependency, so it does not invoke Tauri's Rust build script or need
a running Tauri CLI server. Install the intended Kiki app separately and record
its source/build provenance; runner revision alone cannot identify that app.
The runner uses `XCUIApplication(bundleIdentifier: "com.kiki.desktop")` and native
accessibility: `Rio Host` text field, Connect/Recover/Start/End buttons, and the
`PTT` switch exposed by WKWebView for the pressed-state control. No product
commands, injected PCM or hidden app state are used.

Set `KIKI_UI_DERIVED` to an ignored build directory (for example,
`$PWD/target/ios-ui-simulator`). From the repository root, build the Simulator runner:

```bash
xcodebuild build-for-testing \
  -project crates/kiki-desktop/gen/apple/kiki-desktop.xcodeproj \
  -scheme KikiClientUITests -configuration debug \
  -destination 'generic/platform=iOS Simulator' \
  -derivedDataPath "$KIKI_UI_DERIVED" CODE_SIGNING_ALLOWED=NO
rg --files --no-ignore "$KIKI_UI_DERIVED/Build/Products" -g '*.xctestrun'
```

Select the emitted `.xctestrun` as `KIKI_UI_XCTESTRUN`. For a physical runner, use
`-destination 'generic/platform=iOS'` and external
`DEVELOPMENT_TEAM="$KIKI_TEST_TEAM"` instead of disabling signing. Provisioning,
installation and physical execution belong to the operator; no team or device
identifier is committed. Run one explicitly selected case:

```bash
TEST_RUNNER_KIKI_UI_ENDPOINT="$KIKI_UI_ENDPOINT" \
  xcodebuild test-without-building -xctestrun "$KIKI_UI_XCTESTRUN" \
  -destination "$KIKI_UI_DESTINATION" -parallel-testing-enabled NO \
  -only-testing:KikiClientUITests/ClientIdleUITests/testGeneralAudioTurn
```

For an explicitly authorized silent first-media diagnostic, select
`testSilentFirstPTTEndAndExplicitRecovery` instead. It uses a two-second public
PTT hold without an acoustic stimulus or response expectation, releases and Ends,
then backgrounds/foregrounds the app, Ends the retired attachment and explicitly
Connects back to idle without Start/replay. End must close the operation and
disable PTT; a transient Ready label is not stable-readiness proof. Final Ready
and an empty transcript are required only after explicit fresh Recover. All
connected physical selectors, including General and continuous Fallon, use the
same End-closure check: no active operation, disabled PTT, and idle Ready or
Disconnected. This does not weaken fresh-response/lesson checks or grant stable
readiness; the next operation still requires explicit Connect/Recover and Start. A UI pass alone is not native DSP or
capture evidence: pair it with fresh same-owner `capture_started` and
`capture_release_muted` native records, and inspect the failing graph stage if
absent. The child build check compiles this driver without executing it.

Use `platform=iOS Simulator,id=...` or `platform=iOS,id=...` for the destination.
`TEST_RUNNER_` forwards the endpoint to the runner, not the subject app. Missing
endpoint explicitly skips connected cases; a zero-test result is not proof.
Select `testInstalledClientIdleControls` for bootstrap only: it activates the
installed app and checks disconnected controls without Connect, Start or capture.

`testLocalNetworkDenialThenExplicitRecovery` and
`testMicrophoneDenialThenExplicitRecovery` are selected physical permission cases.
They reset only Kiki's corresponding public protected resource while idle,
re-prompt, deny, assert disabled capture, then explicitly recover. Reset can
terminate the app; these are idle re-prompt/recovery checks, not active permission
revocation or seamless drill recovery. Alerts are distinguished by Kiki's exact
purpose text; unknown alerts or choice labels fail rather than auto-approve.
The helper reads dialog text from one immutable XCTest snapshot per application,
accepts alert/sheet presentation, and scopes the tap query to that same exact
resource purpose. A live indexed-text read failed during an iPhone 12 mini LAN
dialog transition; that run established no LAN result and was a driver observation
failure. Changing presentation must not approve another resource. The corrected
driver subsequently passed both selected physical denial/recovery cases on the current
mini build; see the [current physical record](#current-physical-ios-record-2026-10-26).
The earlier LAN observation failure does not establish an app permission defect.

`testTrainingFallonContinuousJourney` uses one activation and one Training
operation for spoken Begin, initial call and correct readback from the
[Fallon lesson card](../specs/radio-training-fallon-departure.md), then explicit
End. Each turn waits for an additional Rio/Tower/Instructor entry and checks
that entry's own paragraph for the relevant lesson facts; a retained role label
or earlier clearance cannot satisfy a new turn. Before PTT, the driver requires
an observed immutable response-count baseline. An unavailable snapshot fails the
journey rather than becoming an empty transcript; an observed empty transcript
remains a valid zero baseline. After each response it provides
a labeled 30-second listening observation window. This does not certify complete
playback: the operator and Host media evidence must establish that the whole
brief/clearance was heard before the next PTT. Root supplies actual speech after
a fresh capture marker. `testFixtureFreshResponseProgression` checks fresh-entry
selection over two real Simulator PTT turns against the deterministic Host only.
These driver assertions do not replace Host-owned grading or fresh-drill-after-loss
qualification, which remains a separate required physical gate.

`testTrainingFallonLossThenFreshBriefing` uses the same endpoint and public
controls with real Training. After a fresh brief and clearance, the operator
closes only the owned Rio Host connection after independently observing accepted
native clearance playback completion, then restarts Training at the same endpoint
within the existing listening window. The test requires Disconnected with empty
transcript and disabled controls, explicit idle Recover, explicit Start and a new
Begin yielding the initial briefing without prior completion/evaluation. The
operator supplies acoustic stimuli only after accepted input; UI/time alone
cannot certify playback completion or the connection-loss boundary.

`testFixtureCaptureLossThenExplicitRecovery` and
`testFixturePlaybackLossThenExplicitRecovery` use the corresponding deterministic
Host fault mode below. Supply the fault Host as `TEST_RUNNER_KIKI_UI_ENDPOINT`
and a separately prestarted normal General fixture as
`TEST_RUNNER_KIKI_UI_RECOVERY_ENDPOINT`. Each case uses a three-second real PTT
to allow cold physical VP setup before PCM admission. The original one-second
hold ended before Host input on the mini and triggered no fault; that failed
attempt establishes no loss result. Each case requires Disconnected/disabled Start+PTT and an empty transcript, then explicitly
Connects to the recovery fixture, verifies idle, explicitly Starts and Ends.
Confirm the Host's accepted-frame/partial-playback fault records and new operation
identity separately. This proves General client retirement/recovery; it cannot
establish abandonment of an actual Training drill or a fresh briefing after loss.
Against the retained `91b9f78` Simulator app, each named case passed once:
capture loss in 56.265 seconds at 480 admitted input samples, and playback loss
in 39.226 seconds at an accepted 1440/24000-sample partial prefix. Both reached
empty disconnected state and explicit idle recovery/Start/End on a separate
owned fixture. These are Simulator client/gateway results, not physical loss proof.

`testOperatorMediaRetirementThenExplicitRecovery` is physical-only and requires
`TEST_RUNNER_KIKI_UI_OPERATOR_ACTION` equal to `headset`, `lock` or `interruption`.
Use a normal General fixture endpoint. Act only after a fresh native capture
marker during the 19-second hold. For headset, attach during capture and detach
in the labeled 30-second restore window. Record the actual route pair externally;
elapsed time is not hardware evidence. For lock, keep the phone locked/backgrounded
until `OPERATOR_LOCK_BACKGROUND_OBSERVED_UNLOCK_AND_OPEN`, then unlock and reopen
the existing app. The driver does not activate the app while locked or query its
PTT switch in background. For interruption, invoke a genuine OS interruption
manually (for example Siri) during capture and dismiss it in the restore window.
Record the actual native retirement source. Siri-triggered scene resignation
can establish retirement through the scene fence; it does not establish dedicated
`AVAudioSessionInterruptionNotification` callback handling when that callback is
absent. No synthetic notification or private hardware button is used. Failure of
the public gesture under lock/interruption is a failed driver run, not a hardware
acceptance result.
The common foreground tail requires disconnected/empty/disabled state and explicit
Connect, Start and End. Hardware actions, audibility and native/Host retirement
records remain separately required evidence.

General now requires a fresh, nonempty response paragraph within 90 seconds,
read from an immutable transcript-region snapshot. An empty Rio placeholder or
retained earlier response does not satisfy the turn. Optionally set
`TEST_RUNNER_KIKI_UI_EXPECTED_RESPONSE_FRAGMENT` to a case-insensitive fragment
of the explicitly supplied test corpus, such as `violet harbor`; this accepts
both numeric and spoken-number renderings without requiring an exact sentence.
For a controlled physical phrase run, set the fragment and independently confirm
the audible reply; a body-only UI pass is not semantic or acoustic qualification.
An iPhone 12 mini controls/End case passed while no audible response was confirmed
and its Rio body was empty. That historical run is not a General voice
qualification; the [current physical record](#current-physical-ios-record-2026-10-26) supplies a fresh
response and independently confirmed audible reply. No volume,
gain or provider cause follows from the placeholder observation.

The General case uses a bounded 19-second public PTT press and a 30-second
response/listening window before End. The hold stays below the shared 20-second
sample capacity (480000 samples at 24000 Hz). `PTT_REQUESTED` cues observation only:
synchronous XCTest press cannot observe UI admission during the hold. The
operator must establish actual admission before playing acoustic stimulus. Native
`phase=capture_started` records observe the successful, wire-acknowledged engine
start and current-generation check, with owner token, capture epoch and Unix
milliseconds. They grant no continuing authority; later retirement still wins.
Use only a fresh marker for the current test. The controller can read its text
from Apple Console and trigger preloaded corpus playback in the same public UI
automation call, avoiding a model/image roundtrip. Record stimulus start/end and
release timestamps to establish overlap; a requested press or stale marker must
never trigger stimulus. `PTT_RELEASED` and response-visible markers record
UI progress; neither transcript nor elapsed listening time proves completed or
audible playback. Host/media records and acoustic evidence remain separate.

An early physical General UI flow passed with a provider greeting but no controlled
corpus. In the later 19-second attempt (`0c94c27` runner, `880db7a` app), the Mac
corpus started at 22:59:52.970, after the test ended at 22:59:46.087. The earlier
Transmitting screenshot was followed by a delayed model/tool roundtrip. This is a
synchronization failure, not controlled ASR, acoustic playback or General voice
qualification. The capture marker supports a time-correlated retry; it does not
retroactively qualify either attempt.

Initial runner observations on 2026-10-24 are scoped setup/software evidence.
The first idle-only Simulator pass used the older installed app; the phone
bootstrap passed one idle case in 5.854 seconds against installed app `9dafcc0`
on iPhone 17/iOS 27.0.1 (24A446), without tap, type, Connect or permission changes.
A later Simulator run rebuilt and installed the current `5575bf0` source tree
(including the `9dafcc0` runtime/Scene changes), then passed the named General
fixture case once in 56.130 seconds. The production fixture Host committed
333,600 native input samples, delivered the 24,000-sample tone with generation
completion, accepted measured prefixes through complete, and observed End.
This was Simulator microphone input and deterministic output, not cloud General
conversation or physical iPhone acoustics. An earlier caret-based endpoint erase
and an in-press predicate watcher failed. Command-A replacement passed in
Simulator but did not select text on the physical phone; it is no longer used.
The helper now retains an exact existing endpoint, types a fresh empty field,
or uses the observed public Select All edit menu for replacement, then asserts
the exact resulting value. The selected Simulator retention/replacement case
passed once in 14.143 seconds, including repeated recovery without editing and
replacement of a deliberately altered value. No unsupported `PTT_ACTIVE` claim remains. One zero-test invocation
was excluded; only an actual executed named case is counted.

Focused physical permission execution at `82465b9` ran two named cases and
failed both on endpoint editing. A1 did specifically deny the LAN alert and
observed Disconnected with disabled Start/PTT (`LAN_DENIED_IDLE`), but its recovery
input duplicated the endpoint. A2 failed the same exact-value assertion before
its microphone prompt. This is partial LAN-denial evidence and a driver defect,
not successful permission recovery or a product permission failure. No General
or audio journey ran in that invocation.

At `51a3ab8`, the physical retry retained the exact endpoint and reached both
permission dialogs. Both denial halves left Start/PTT disabled. After LAN Allow,
the app remained Disconnected; the next explicit Connect reached the microphone
prompt. After microphone Allow and one explicit Recover, it remained Check devices
with device identity/format guidance. Both named tests failed; neither permission
recovery nor audio acceptance passed. The driver now permits one explicit Recover
after an observed LAN grant while Disconnected. The separately selected
`testExplicitIdleReadinessRecoveryOnce` performs exactly one Connect from observed
idle (including Check devices with Start/PTT disabled), requires Ready to start,
and never resets permissions or starts an operation. Capture native console output
with this probe to diagnose readiness failure. At that head, a possible cold
device setup delay was unproven and production behavior had not yet changed.
The once-only probe passed against the then-installed Simulator app and
loopback fixture Host (one test, 10.258 seconds); this establishes its UI action
and readiness assertion, not physical recovery. Simulator and unsigned iPhone
runner build-for-testing also passed.

The subsequent physical once-only probe at `0d12f89` failed (one test); the
app remained General / Check devices without Start, input or output. The attached
app console contained only launch/wait lines and did not identify the native
cause. Native preparation and first-media stages now emit bounded
`KIKI_MEDIA_PREPARE` unified-log records directly under subsystem
`com.kiki.desktop`, category `native-media`. Earlier stdout diagnostics passed
through Tauri 2.12's chunked `StdoutRedirector` (category `app`), which could
aggregate causal events; neither stdout nor stderr reaches ordinary
`devicectl`/`simctl` console capture. Read Simulator records with the public
command below. On the physical device, select the connected iPhone in Apple
Console and filter `KIKI_MEDIA_PREPARE`. Stage events use notice level; include
Info Messages when inspecting older builds. Observation adds no media admission,
session activation, tap, PCM retention or network activity.

First-media records distinguish IO-node acquisition, VP enablement, graph
connection, prepare/start, native mute verification, actual versus expected
formats and owner-generation rejection. Notification retirement is logged after
synchronous media revocation but before foreign node cleanup can block.
`engine_source=unpublished_or_other_graph` does not establish which engine caused
an event. No notification exemption or format adoption follows from these logs.
The original `1f38130` first-PTT failure did not establish a native cause.
At the `3bbb8e8f` diagnostic checkpoint, a silent normal-app sharing-off trial
recorded a route-configuration-change notification (reason 8) during VP enabling:
the owner retired, although engine start, native mute and format checks later
succeeded. Sharing-on trials separately recorded engine-start error 2003329396
(`com.apple.coreaudio.avfaudio`), with or without that route event. Those are two
observed conditions, not one established cause. Readiness-only and standalone
VP probe success do not establish normal-app first-media success.

The subsequent `ede04606` silent sharing-off trial exposed an overly strict
comparison: session raw input channels changed from 1 to 4 during VPIO enablement,
while category/mode, sample rate and output channel count stayed unchanged. The
old route comparison included port channel counts and could not independently
establish whether physical UIDs matched; it rejected the transition before start.

The owner scopes one pending route8 snapshot to its own synchronous VP-enable
call on a newly created graph. The callback grants no readiness. Input physical
identity (nonempty UID/type and cardinality) stays strict and private. Only raw
input-channel shape may settle differently, with positive known channel counts,
unchanged desired category/mode/options, input availability, sample rate and
complete output identity/shape. The pending previous route must exactly match
the initial snapshot, and pending current facts must exactly match settled final
facts. Without a pending event, all final facts must remain unchanged. Processed
engine IO-format/capability checks and the mono 24 kHz converter path are unchanged;
raw hardware channel counts are never substituted into that path.

The scope closes immediately after the setter, without a timer or retry, before
post-setter getters or engine start. Missing/duplicate/foreign/late events,
unknown UIDs, mismatched settled facts, output/rate changes, other lifecycle
events and End remain fail-closed. A known revoked owner cannot proceed to engine
start. End revokes generation and this scope before waiting for serialized
foreign cleanup. `vp_setup_closed` reports separate input-hardware/output-route
and pending/final equality booleans without names/UIDs. Physical verification
remains required; synthetic raw-shape acceptance is not native DSP success.

[Apple's Device Hub guide](https://developer.apple.com/documentation/xcode/interacting-with-your-app-in-device-hub)
explicitly documents camera/microphone access conflicts while interacting with a
physical device in Device Hub. An active sharing view therefore cannot establish
reliable iPhone microphone qualification. This constraint does not mean every
2003329396 error is caused by sharing, nor authorize a capture bypass. The operator
has approved sharing off during acoustic trials, with sharing on only before and
afterward for status inspection. The current physical record below separates
silent lifecycle validation from acoustic/provider qualification. Silent runs alone establish no audible result.

The command channel reports a full bounded queue separately from a disconnected
worker. End on a finished worker joins its completed cleanup and returns a safe
idle snapshot; a stop flag alone is not completion. Repeating End after the
handle has already been reaped preserves its causal recovery reason. Unfinished
handles still report pending cleanup, and a panicked join retains its failure
rather than becoming a false "still cleaning up" result. Explicit Connect/Recover
retains its existing bounded retirement check before replacing the worker.
Readiness loss alone is not evidence of cleanup failure: final local End preserves
the causal disconnect reason. Explicit End with unavailable media reports
"Device media unavailable; explicitly Connect / Recover, then Start" while
retaining readiness/Start fences and unfinished/failed cleanup checks. These
software checks do not establish the native cause or a successful physical
recovery/acoustic trial.

```bash
xcrun simctl spawn "$KIKI_UI_SIMULATOR" log show --last 5m --style compact \
  --predicate 'subsystem == "com.kiki.desktop" AND eventMessage CONTAINS "KIKI_MEDIA_PREPARE"'
```

The earlier stderr build at `4bc5d83` and stdout build at `2fadee39` did not
produce direct console records. The `2fadee39` Simulator app/runner probes
passed twice (one test each, 10.520 and 3.794 seconds); unified logs showed native
readiness at 57 and 55 ms, with one built-in microphone and speaker. The physical
USB probe at `2fadee39` failed (one test, 43.828 seconds): main entered active
with microphone granted at 5 ms; readiness became true, then a route-change
notification retired the owner at 321 ms. No external route change, Start or
audio occurred. Its route-reason and previous route were not recorded, so a
category/override cause is unproven. First-retirement diagnostics now include the
public route-reason value, previous/current port types/counts, category/mode and
input availability; notification retirement remains immediate and unchanged.
Correlate the numeric owner token across Rust create/readiness result and Swift
queued/main/session result, elapsed milliseconds, permission/foreground status,
route port types/counts, retirement notification name, or NSError domain/code.
These records omit PCM, speech, route names and hardware identifiers.

`phase=session_observation` adds a read-only snapshot at explicit preparation and
at an already successful output graph start. It reports current port types/counts,
category/mode/options, hardware format, output-volume scalar, application input
mute, input gain and other-audio hints. Output-start also reports existing player
and mixer volumes and running flags; it creates no diagnostic node or activation.
All getters and writes run outside owner locks and real-time callbacks.
`output_muted_raw` is paired with `output_muted_valid`: the SDK supports this
mute API for PlayAndRecord only in Default mode, so a false raw value under the
current VoiceChat mode is not proof of an unmuted audible path. Similarly,
`input_gain_raw` is valid only when `input_gain_valid` is true. Application input
mute can zero input samples; it does not report the physical hardware mute state.
Neither port type, volume scalar, graph start nor device-reported completion
proves acoustic audibility. The earlier VoiceChat configuration used separate
engines without explicitly enabling Voice Processing; it did not establish the
cause of the physical input/output observations.

The native media owner now enables Voice Processing on one lazy shared engine,
with both IO nodes enabled and matching hardware IO formats. There is no input
to output monitoring connection. Connect/Recover prepares only session permission
and route readiness: it does not allocate/start this engine, install a tap, retain
PCM or certify DSP capability. The first admitted native-media request prepares
and starts the graph with native VP input mute requested. Mute readback must be
verified before any input tap or player start; failure stops the graph, revokes
readiness and reports unavailable media. There is no non-VP fallback.

During output-only use the input stays natively muted and has no app tap.
Only acknowledged PTT may install the input tap and unmute; app ingress additionally
checks its current capture epoch and unmuted admission fence before conversion
or retention. Release fences ingress and mutes before removing the tap and
flushing previously admitted converter history. Capture release preserves pending
output; output cancellation preserves admitted capture. After the first admitted
media, the operation retains one warmed graph across input release and normal
output completion. Between PTT windows native input stays muted, with no app tap,
callback retention, conversion or upload. No engine starts at Connect/Ready.
End/retirement fences both directions, clears retained media and stops the graph.
Native VP mute differs from `input_muted_application`; it is not hardware-off or
a promise that no microphone privacy indicator appears while the operation's
warmed engine is running, including the muted interval between turns.
No muted-speech listener or pre-roll is installed. Existing route/engine,
interruption and foreground retirement remain fail-closed, including setup
notifications outside the exact initial-category exception and the synchronous,
exact-fact VP-enable scope described above.

A physical silent `624478fa` run verified same input hardware, the owned raw
1-to-4 channel transition, native VP/mute/AGC, processed 48 kHz mono format and
19,200 committed input samples. It then retired after release tore down the idle
graph and emitted route8; no response or sound was generated. Keeping the warmed
graph removes that between-turn teardown, without exempting route events. The
current physical record below supplies subsequent release/output/End observations on `3b117cb2`. `graph_stopped` reports
the retained engine's actual running flag after cleanup; it proves neither
hardware microphone shutdown nor audibility.

[NC-05](../specs/native-client-voice-session.md#nc-05--end-and-bounded-loss-detection)
requires local media stop at End; [NC-07](../specs/native-client-voice-session.md#nc-07--reconnect-and-finite-resources)
requires fresh operation authority without process surgery. End does not promise
that iOS route authority survives native teardown. A genuine post-teardown event
still retires the owner; show disabled controls and require explicit idle
Connect/Recover before a fresh Start. No End-specific route8 exemption or automatic
resume is added. The silent driver observes closure, then validates final idle
readiness through its explicit recovery path rather than assuming stable Ready
immediately after End.

Normal iOS output finalization rechecks native readiness after stopping the
identified output. Measured drain alone cannot authorize `complete` when that
cleanup retires native authority. The existing worker treats finalization error
as output failure; interruption still returns only the conservative measured
cursor even when readiness is lost. The source-owned `rust-finalization` native
harness case crosses the real Rust adapter/Swift C ABI with a synthetic renderer
and verifies failed cleanup, successful completion and interruption separately;
see the [module test commands](../../crates/kiki-desktop/src/README.md#ios-client-and-native-media).
It performs no native IO and does not qualify physical playback.

Successful capture/output diagnostics include `vp_input_enabled`,
`vp_output_enabled`, `vp_input_muted` and `vp_agc_enabled`. Apple documents AGC as
enabled by default with VP; a flag alone does not establish acoustic processing
quality. A native capability failure records `vp_capability_failed` and then
`vp_graph_failed`, without PCM, names or hardware identifiers.

On 2026-10-25, permission-correct, microphone-declared harness bundles on iPhone 17
Simulator/iOS 26.5 and iPhone 18 Pro Simulator/iOS 27.0 exposed a VoiceIO component
and input/output EnableIO=1. Both VP-enabled flags were true, but native mute
remained false. Underlying public mute reads returned success without writing the
sentinel value; AGC reads returned -66631. The active-input probe counted one
metadata-only callback (4800 frames) and retained no PCM. Both graphs stopped;
these are capability failures, not DSP passes. The production first-media path
is separately checked to fail closed before tap/play/PCM on the tested Simulator.
Native owner tests use an explicitly labeled, compile-time-only synthetic IO
double for shared-graph lifecycle, ingress and playback bookkeeping. It is absent
from production builds and cannot qualify real VP mute, AEC, NS, AGC or acoustics.
Current built-in-route VP/acoustic observations are recorded below; they do not
qualify DSP quality or the remaining physical acceptance cases. A separate
metadata-only native-component probe on iPhone 12 mini/iOS 27.0.1, using production native source at `7ef66c7`, observed both VP
nodes enabled, native input mute true and AGC enabled true. It used no synthetic
IO double, input tap or acoustic trial. It did not exercise the normal
Tauri/Rust/Rio voice path or establish the cause of earlier silence.

For microphone-capable native diagnostics, keep Device Hub physical screen
interaction off. Filter Apple Console for `KIKI_MEDIA_PREPARE` and correlate the
fresh owner token/timestamp with the selected test and current route.
`stage=output_start` is passive instrumentation, not a reason to initiate audio.
Historical route records and sharing/non-sharing energy differences do not
establish a current route/volume or causal gain defect.

At `60c7305`, two physical once-only probes failed without Start or audio. Native
preparation completed at 328 and 795 ms on a granted built-in route, after the
300 ms Rust budget had invalidated the owner; neither produced a route reason.
The finite preparation budget is now 1500 ms with the existing 10 ms polling,
asynchronous main-thread setup and failure path. This remains below the worker's
two-second retirement wait and five-second silence boundary; it is not a device
latency guarantee or permission-wait mechanism. All route, engine, interruption,
foreground and generation retirement rules remain unchanged. A fresh physical
probe must check the budget correction and obtain any delayed route reason;
the earlier brief-ready/route-retirement failure remained unresolved at that head.
A complete unchanged `3960dfc` physical comparison then reached native readiness
at 321 ms, configured a usable built-in route at 324 ms, and retired at 326 ms on
route reason 3 (`categoryChange`). The previous route had no input and one
speaker; the current route had one built-in microphone and one speaker, with
PlayAndRecord/VoiceChat active. No external route action, reset, Start or audio
occurred. The readiness test still failed. An earlier incomplete capture and
interrupted debugger attempt do not establish a native deadlock or watchdog exit.

The native owner avoids redundant category/mode/options setup and recognizes
at most one expected category-change notification from its first explicit
preparation, including owned activation when configuration already matches.
This exception is tied to the original generation, notification previous-route
identity, desired configuration and exact prepared route/format. Hardware UIDs
are compared privately, never logged. A pre-ready expected notification occupies
one pending slot; it grants no readiness and is validated against the initial or
completed hardware snapshot only after session setup completes. Session getters
run outside the owner lock; readiness commit rechecks generation under lock.
The single-use preparation budget is never rearmed on the same owner, even if
preparation fails. Explicit Recover constructs a fresh owner. The exception
closes before any capture/output attempt, End or retirement.
Duplicate, missing/unknown or other route reasons, mismatched identity/format,
engine, interruption, foreground and reset events still retire the owner.
This corrects the observed self-setup category event, not a proved deadlock.
Native regressions exercise the production notification consumer with deterministic
route/configuration facts, including a distinct initial Ambient/Default session
and a desired-category pre-activation notification. The no-IO
`activation-preparation` mode exercises production arming, pending/delayed commit,
exact fact rejection, single-use failure, media attempts and End/stale closure;
it does not call session activation or certify physical recovery.

A silent `d8656d1d` normal-app run kept the operation active after capture/release,
committed 19,200 samples without a reply, and stopped the app engine at explicit
End before the genuine teardown route event. The subsequent fresh Recover failed:
configuration was already PlayAndRecord/VoiceChat, so the old arming condition
excluded its owned `setActive(true)` categoryChange at 160 ms. Arming now covers
that owned first activation with the same exact before/previous/current/prepared
facts and generation checks. `initial_setup_armed` identifies whether category
rewriting is required; rejected events report equality booleans without UIDs.
The current physical record below supplies the subsequent normal-app silent
recovery result at `3b117cb2`.

With signed app `880db7a` on iPhone 17/iOS 27.0.1 (24A446), the focused physical
run passed all three selected tests: once-only readiness (6.306 seconds), LAN
Deny/Allow with explicit post-grant Recover (17.702 seconds), and microphone
Deny/Allow with explicit Recover (14.306 seconds). The saved `0d12f89` UI driver
is byte-identical at `880db7a`. Both denials left Start/PTT disabled; restoration
returned idle without autoStart, capture or output. Native configuration completed
at 339/325 ms, the expected initial category event was consumed at 345/329 ms,
and readiness completed at 347/331 ms on the built-in microphone/speaker route.
These are readiness/privacy results, not physical voice qualification. Local
artifacts are `target/ios-ui-phone-readiness-permissions-880db7a.log` and the
matching `.xcresult`.

Verification allocation has two reasons for physical work. Real routes,
acoustics and Local Network privacy are not equivalently established in Simulator.
The issue also expressly requires physical microphone permission denial/recovery,
OS interruption, background/lock/foreground retirement, loss during capture and
playback, and a complete LAN General/Fallon journey with fresh-drill recovery.
Run those required physical cases once with their actual route/stimulus recorded.
UI/endpoint/control regressions and the version/busy/order/bounds/deadline/stale
protocol matrix stay in automated or Simulator checks. Idle bootstrap is setup,
not voice acceptance. The continuous Fallon driver is supplied for explicit
selection, together with fixture-loss and operator-retirement drivers. The current
physical record below supplies the continuous Fallon result. Controlled physical TCP loss and fresh-drill recovery are recorded below;
operator route qualification remains deferred. The current record includes lock
and Siri interruption retirement through the scene fence.

### Deterministic production Rio gateway for iOS

For a credential-free General media/lifecycle check, start this test-owned Host:

```bash
npm --prefix rio run test:ios-host
```

It prints an ephemeral `tcp://127.0.0.1:PORT`. Connect the installed simulator app
to that exact endpoint. The Host uses production `NativeGateway` and
`ConversationSession` with the existing deterministic provider. After explicit
Start and an actual PTT capture/release, it returns a fixture transcript and a
one-second 440 Hz tone. It does not transcribe the microphone, call a provider,
run Core or exercise Fallon dialogue. JSON observations report committed sample
counts, output admission, device-reported playback prefixes, aborts and operation
retirement. `commit`, `fault_capture` and partial `input_discarded` observations
include per-utterance `energy`: admitted sample count, absolute peak, nonzero
sample count, sum of squares and RMS in signed PCM16 sample units. Aggregates
reset after successful commit/discard and operation retirement; rejected frames
do not contribute. They distinguish digital silence from nonzero signal, not
intelligible speech or the acoustic source. No additional PCM is retained and
PCM/credentials are not logged. SIGINT/SIGTERM close only this
Host and its private temporary directory. A second test invocation creates a
separate endpoint; do not substitute or stop a user's Rio service.

For a physical phone, opt into a selected LAN bind with `--lan` and the existing
Rio endpoint settings. The Mac must own the numeric address and the selected
port must be free. Set `FIXTURE_PORT` to the chosen unused nonzero port in your
terminal. For example, if the Mac owns `192.168.100.152`:

```bash
RIO_REMOTE_LISTEN="192.168.100.152:${FIXTURE_PORT}" RIO_REMOTE_ALLOW_LAN=1 \
  npm --prefix rio run test:ios-host -- --lan --lose-capture
```

Use `--lose-playback` for the playback-loss run, or omit the loss flag for a
fresh normal fixture Host. The production endpoint selector validates the
explicit address, port and LAN opt-in before allocating a root, provider or
listener; DNS and wildcard binds remain rejected. `--lan` requires an explicit
`RIO_REMOTE_LISTEN`, so it cannot accidentally select the production default
port. Without `--lan`, inherited remote settings are ignored and the Host retains
its ephemeral loopback default. The ready event prints the actual endpoint,
including IPv6 brackets when applicable. Do not replace an existing Rio service
or local voice provider; start each fixture run separately and stop only its
owned listener.

For loss at an observed media boundary rather than a wall-clock guess, choose
one one-shot fault when starting a fresh test Host:

```bash
npm --prefix rio run test:ios-host -- --lose-capture
npm --prefix rio run test:ios-host -- --lose-playback
```

Run these separately. Capture loss closes this Host after its first validated
input frame reaches the provider, logging `fault_capture` and its sample count.
Playback loss closes it after the first accepted `playing` acknowledgement with
a positive prefix below the 24,000-sample fixture total, logging `fault_playback`.
Both synchronously revoke admission before another line in the same TCP chunk
can commit input or complete playback. They then retire the session, remove the
temporary root and report `fault_closed`;
the process then exits. A timer alone does not prove either boundary. Check that
capture loss produced no commit/output and playback loss produced no accepted
complete report. Launch a fresh normal Host and explicitly Recover/Start for
fresh input; do not treat reconnection as resumed speech.

Loopback runs cannot establish physical LAN reachability or phone privacy
behavior. A run through an actual phone and LAN can establish the observed
native-media and TCP-loss boundary, with its route and stimulus recorded, but
the fixture provides no ASR, cloud dialogue or Fallon drill. Tone playback alone
does not certify acoustics or complete physical General/Fallon acceptance. The
automated companion is `npm --prefix rio test -- tests/e2e/ios-host.test.ts`.

## Run on one Mac

Use Apple Silicon macOS, the existing [setup prerequisites](../getting-started.md#prerequisites)
and [macOS preparation](../getting-started.md#offline-macos-preparation).
Install repository, Rio and desktop dependencies as described there. Keep provider
credentials in Rio's existing [OpenAI setup](../../rio/README.md#personal-route-credential-recipe).
General needs no Core. From the repository root, start the Host in one terminal:

```bash
RIO_CLOUD_SOURCE=native_client RIO_PROVIDER=openai RIO_CONVERSATION_MODE=general \
RIO_CLIENT_TRANSPORT=tcp RIO_REMOTE_LISTEN=127.0.0.1:7202 npm --prefix rio run dev
```

In Kiki Settings select `rio_client`, then restart as required by
[desktop composition](../../desktop/README.md#rio-client-mode). Launch the client
from a second terminal so it inherits the destination:

```bash
KIKI_RIO_CLIENT_ENDPOINT=tcp://127.0.0.1:7202 npm exec --prefix desktop -- tauri dev
```

Select real microphone/output devices and grant microphone access. Confirm Rio's
General mode and device readiness, explicitly Start, hold PTT while speaking,
release, hear the response, then End. Readiness alone never captures audio.
For Training, stop the owned Host, follow the existing
[MLX role voice setup](../../rio/README.md#mlx-role-voice-setup), then use the same
Host command with `RIO_CONVERSATION_MODE=training`. Explicitly Start and say
“Begin” through PTT; complete the [Fallon drill](../specs/radio-training-fallon-departure.md).
Do not run two Hosts on the same port. Client End/quit leaves the Host alive.

For later LAN testing, bind Rio to the Mac's actual numeric LAN address with
`RIO_REMOTE_ALLOW_LAN=1`, and point the client to that same address and port.
For example, if the Mac owns `192.168.1.20`, use
`RIO_REMOTE_LISTEN=192.168.1.20:7202` and
`KIKI_RIO_CLIENT_ENDPOINT=tcp://192.168.1.20:7202`. Arrange OS network access on
the trusted network. This is configuration guidance, not completed LAN proof.

Loss ends authority and abandons the active drill. Reconnect performs fresh hello
and shows an idle attachment; PTT remains disabled until explicit Start. Start a
fresh drill, with no resumed progress or replayed speech. Changing destination
creates a new attachment; no cryptographic changed-Host detection is available.

## Exchange examples and rejection evidence

These are compact examples against the shared schema, not a second wire definition.
Each line is an LF-terminated JSON object. A normal loopback TCP client begins:

```json
{"type":"hello","request_id":1,"version":2}
```

Rio's dedicated response binds its selected mode before device admission:

```json
{"type":"hello_reply","request_id":1,"version":2,"result":"ok","mode":"general","reason":"version_accepted"}
```

Only after the real device owner establishes readiness does the client send and
await the successful acknowledgement of:

```json
{"type":"media_ready","request_id":2,"ready":true}
```

An explicit user Start sends:

```json
{"type":"start","request_id":3}
```

The successful reply supplies the operation ID. Use that returned ID for
[PTT press, contiguous input, exact release and measured playback](native-client.md#payload-examples-and-sequence).
PTT press must succeed before audio; playback completion requires actual device
drain. Finally, for an illustrative returned operation ID:

```json
{"type":"end","request_id":6,"operation_id":"0123456789abcdef0123456789abcdef"}
```

The [shared fixtures](../../contracts/fixtures/native-client.json) and codecs
validate these message families. The Rust TCP worker test
`tcp_worker_orders_hello_start_capture_release_playback_and_end` in
[client_transport.rs](../../crates/kiki-desktop/src/client_transport.rs) exercises
the ordered positive family; the [actual-peer runner](../../rio/tests/sim/native-client.ts)
exercises production Rust/Rio General, Training and DCS over TCP with fixture media.

Each rejected family below changes one named dimension of an otherwise valid
configuration or exchange. State-dependent failures use the shared lifecycle;
schema-valid does not imply admitted.

| Changed dimension | Rejected example or condition | Source-owned evidence |
| --- | --- | --- |
| Version | Hello `version: 1` instead of `2` | [TCP/Unix gateway tests](../../rio/src/transport/native-gateway.test.ts), Rust `tcp_incompatible_version_never_prepares_media_and_explains_update` |
| Destination syntax | Empty endpoint, or numeric destination replaced by `localhost` | [Client endpoint tests](../../crates/kiki-desktop/src/client_endpoint.rs) |
| Bind opt-in | Specific LAN address without `RIO_REMOTE_ALLOW_LAN=1` | [Remote endpoint tests](../../rio/src/transport/remote-endpoint.test.ts) |
| Bind address | Replace numeric loopback with `0.0.0.0:7202`, even with opt-in | Remote endpoint tests, including production startup rejection |
| Selector | Replace `tcp` with `udp`, or add remote settings to Unix | Remote endpoint tests |
| Operation identity | Replace current operation ID with a retired ID | TCP/Unix gateway tests and actual-peer runner stale-input/recovery cases |
| Input continuity | Change only the next `start_sample` to a discontinuous position | TCP/Unix gateway tests and [session tests](../../rio/src/conversation/native-session.test.ts) |
| Wire shape/size | Add an unknown field; separately exceed the line cap | [Codec tests](../../rio/src/transport/native-client.test.ts) and TCP/Unix gateway tests |
| Peer progress | Stop peer traffic while attachment remains open | TCP/Unix gateway timeout cases and Rust transport tests |
| Queue capacity | Saturate the bounded writer/consumer | [Writer tests](../../rio/src/transport/native-writer.test.ts), TCP/Unix gateway tests, actual-peer pressure/End cases |

Finite line, media and queue bounds prevent unbounded retention; reserved control
capacity preserves End, and deadlines revoke stalled ownership. The
[shared bounds owner](native-client.md#framing-and-bounded-delivery) supplies exact
budgets and cleanup semantics; TCP introduces no new media limits.

## Verification and qualification

On Apple Silicon macOS, after repository setup and Git LFS assets are available:

```bash
npm --prefix rio run test:offline-remote
npm --prefix rio run test:offline-native
npm run validate:docs
```

The [package scripts](../../rio/package.json) invoke the same actual-peer runner;
`test:offline-remote` adds `--tcp`, while `test:offline-native` retains Unix.
The [offline runbook](../../rio/README.md#offline-native-client-qualification)
owns prerequisites, build preparation and evidence details. Deterministic fixture
conformance is completed for TCP and retained Unix: gateway, session, worker,
mode/readiness, Start/PTT/End, playback accounting, competition, malformed/oversized
input, stale identities, bounded loss/pressure and fresh recovery. Fixture media
does not establish physical audio.

### iOS software conformance, 2026-10-24

These layers establish different boundaries; none substitutes for physical
Mac/iPhone LAN qualification:

| Layer | Reproducible check | Observed scope |
| --- | --- | --- |
| Shared Rust client and production Rio | `npm --prefix rio run test:offline-remote` and retained `test:offline-native` | General/Training and separate simulated-Core DCS journeys pass. Actual TCP/Unix peers exercise committed input, fixture playback/interruption, End/fresh Start, stale fencing, setup timeout and media/provider/Rio loss. General/Training dispatch no DCS actions. Device/provider stimuli are deterministic. |
| Gateway/session/codec/writer owners | Rio tests for `native-client`, `native-gateway`, `native-session`, `native-writer`, `remote-endpoint` and `tests/e2e/ios-host.test.ts` | 384 tests pass, including version/busy rejection, malformed/oversized lines, ordering, bounds, deadlines and fixture-host cleanup. The fixture Host companion uses a shared hello example and actual TCP; capture and partial-playback faults reject subsequent coalesced lines, normal playback allows a second PTT in the same operation, and temporary-root cleanup uses the platform directory. |
| iOS Rust library | [Backend test procedure](../../crates/kiki-desktop/src/README.md#ios-client-and-native-media) | 17 tests pass on iPhone 17 Simulator/iOS 26.5, including the production codec's shared positive/negative fixtures, endpoint validation and explicit readiness. Three binding-export writers are filtered; repository codegen checks own generated mirrors. |
| Native Swift media | Same backend procedure | Media harness and nine capture cases pass with synthetic AVAudio buffers. Converter tail, continuity/format/time validation, bounds, completion generations and retirement are checked. Real simulator player-stop callbacks before owner retirement are rejected even when typed `dataPlayedBack`; live played-back callbacks advance only while engine/player are running. No physical microphone or audible output is certified. |

The iOS simulator build targets iOS 26.0 minimum using Xcode 26.6 and its iOS
26.5 SDK on macOS 26.6.2 arm64. The initial installed app is disconnected with
unknown mode and disabled Start/PTT. Explicit DNS input (`tcp://localhost:7202`)
is rejected with numeric-address guidance. Those are UI observations, separate
from automated codec and media tests.

### Historical iOS simulator app, 2026-10-24 (pre-fix Host)

These observations used the initial fixture Host at `e63f27cc`. Subsequent review
found missing provider generation completion and deferred loss fencing that could
admit later messages in a coalesced TCP chunk. The recorded runs remain historical
observations; they do not qualify repeated turns or chunk-independent loss. The
corrected Host is covered by the automated second-PTT and coalesced-message
regressions above. At this historical checkpoint the app had not been rerun
with that fix; later scoped fixture-loss runs are recorded in the native XCUITest
driver section. Those later runs do not qualify the new VP acoustic path.
The recorded app also predates the native stop-completion guard: historical
playback observations do not qualify cancellation-before-notification accounting.
That ordering is covered by the native harness above, separately from app runs.

The packaged app at revision `edd4b5b` ran on iPhone 17 Simulator/iOS 26.5 with
the MacBook Air's built-in microphone and speakers. It connected explicitly to
the deterministic test Host's ephemeral loopback TCP endpoint in General mode.
The Host was the production gateway/session; only its provider response was a
fixture. Computer automation held the actual app's PTT for 1.8 seconds; input
came through the native AVAudioEngine tap, not injected PCM. Rio committed
36,000 contiguous samples and admitted a 24,000-sample fixture tone. Device
playback reports advanced monotonically from 1,440 to 24,000 samples, with the
final complete report accepted. The app showed the fixture transcript and
remained active. No ASR, cloud provider, physical iPhone, human pilot or acoustic
listening certification was involved.

An earlier microphone-denial attempt left Start/PTT disabled with Settings and
recovery guidance, without a commit. Restoring the simulated iOS permission and
returning foreground left the app disconnected until explicit Recover and Start.
The first capture then aborted in Apple's RemoteIO initialization with an RPC
timeout, before any input commit. Mac TCC logs showed a pending microphone prompt
for SimulatorTrampoline from that exact app request, answered only after the
abort. After the human granted that Host permission, a fresh explicit recovery
and Start produced the successful native-media run above without a source change.
The initial failure is a simulator setup limitation, not successful capture proof.

Explicit End returned idle readiness with PTT disabled and ended the Host
operation. Going Home ended another operation while the app process remained
alive. Returning via the Springboard icon showed disconnected controls and an
empty transcript; Recover restored idle General readiness without Start. The
intermediate UI also showed generic "Device cleanup failed; restart Kiki"
guidance, although explicit Recover succeeded; that wording does not establish
a failed native cleanup.

Separate one-shot test Hosts then closed TCP at confirmed media boundaries.
Capture loss logged the first accepted 480-sample frame, input abort and operation
retirement, without any commit. Playback loss followed a 40,800-sample input
commit and fixture output; the first accepted 480-sample playing prefix triggered
output abort and operation retirement, with no accepted complete report. Both
Hosts exited cleanly and the app became disconnected with disabled controls and
cleared transcript. These are deterministic Host-initiated TCP closes through the
actual native-media path, not physical LAN packet-loss qualification. A prior
timed shutdown did not prove overlap with capture and is excluded from this proof.

A fresh normal test Host then required explicit Recover and Start. Idle readiness
showed an empty transcript and disabled PTT with no automatic operation or replay.
A new 1.8-second PTT committed 40,800 new samples, followed by the fixture tone;
accepted playing prefixes progressed from 480 through 23,520 samples and completed
at 24,000. End returned idle readiness and ended that distinct Host operation.
All test-owned Hosts were stopped. This historical run observed a fresh simulator
operation after explicit recovery; it does not establish corrected-Host multi-turn
behavior or qualify a physical Fallon drill or recovery of a physical LAN.

### Mac loopback qualification, 2026-10-24

A production Rio Host and actual debug Tauri app used TCP `127.0.0.1:7202` on an
Apple Silicon MacBook Air with its physical Microphone and Speakers. Synthesized
pilot speech was played acoustically during actual PTT and captured by the real
microphone. This was automated acoustic stimulus, not a human pilot, injected
PCM or a subjective listening certification.

General completed explicit Start, microphone input, response and End; independent
microphone recapture confirmed physical response playback. Training completed
the Fallon initial tower call, takeoff clearance, correct readback and drill
completion through the same real-device production TCP path. During another active
drill the client was force-disconnected while Rio stayed alive. Relaunch showed
Training with an empty transcript, idle readiness and disabled PTT until Start;
explicit Start then produced a fresh initial briefing. End returned idle.
This evidence is separate from the older Unix journey and deterministic fixtures.
It does not qualify acoustic latency, echo handling or sustained use.

### Pending physical iOS and LAN gate

The iOS implementation is present; final milestone qualification remains pending.
The earlier build and device-connection blocker has been resolved. The first
installed signed app failed during startup; the scene-compatible replacement
passed the initial physical startup check recorded above. Qualification has
resumed. The focused signed `880db7a` run recorded above passed physical idle
readiness and LAN/microphone denial with explicit recovery; all three cases
performed no Start or audio. Earlier endpoint/permission-driver failures remain
historical observations, superseded for those focused cases. A later human-speech
General turn on 25 October on the iPhone 17/iOS 27.0.1 pair, installed `91b9f78`
(runtime unchanged at `824a504`), passed the selected UI/End case over the
numeric TCP LAN to the production General/OpenAI Host: the user said “Hello Kiki. Say exactly: violet harbor seven”,
the production Host replied “violet harbor 7”, and the user confirmed the reply
was audible. This establishes that observed human General input/output turn.
Synthesized Mac stimuli produced nonzero fixture energy but did not establish
intelligible input in those trials; no gain defect was demonstrated.

On the same original phone, a later pre-Start category-change event caused safe
idle retirement; explicit Recover then reached Training. This is not evidence
that all setup-notification cases are resolved. The Fallon attempt reached a
fresh brief, but the user's full initial call produced empty Pilot text and Tower
clarification. No clearance, readback or completion was established. Training
transcription was unresolved at that checkpoint, without a demonstrated native
gain or PCM-transformation defect. Those historical results do not qualify the
replacement phone. Its own current General/Fallon and selected lifecycle/privacy
observations follow; no final delivery approval is claimed.

### Current physical iOS record, 2026-10-26

The signed app at `3b117cb2` ran on iPhone 12 mini (iPhone13,1), iOS 27.0.1
(24A446), with a MacBook Air (Apple Silicon), macOS 26.6.2 (25G83), and Xcode
27.1 (27A9275). The minimum supported iOS remains 26.0. The phone used its built-in
microphone/speaker over direct numeric TCP on the same trusted LAN. The Mac ran
production `NativeGateway`/`ConversationSession` with OpenAI; provider services
and credentials remained on the Mac, with no Core allocated for General/Training.
The acoustic, silent and privacy runs used the standalone UI runner from
`6bb25e2e`, whose test source was verified identical to `3b117cb2`. The subsequent
fixture-loss runs extended only the fixture PTT hold to three seconds. The real
Training restart used the new selector described above. The signed app was
unchanged throughout.

- **General:** `testGeneralAudioTurn` passed with one fresh response containing
  the controlled fragment `cobalt meadow`. Mac Samantha speech at rate 145
  entered only through the phone microphone, after the first accepted native
  input frame. Native output completed 56,400 samples; the operator independently
  confirmed the phone audibly said “cobalt meadow eight two”.
- **Fallon:** `testTrainingFallonContinuousJourney` passed three acoustic turns
  in one operation without restarting the app. Each Mac-spoken stimulus followed
  fresh accepted native input and the previous output's accepted completion.
  Fresh response checks covered the briefing, clearance, correct readback and
  drill completion against the [lesson owner](../specs/radio-training-fallon-departure.md).
  Native output completed 351,600, 389,770 and 73,746 samples; the operator
  confirmed all three phone replies audible. Training used OpenAI with the
  existing local MLX Kokoro `am_adam` role voice. End closed the operation and
  disabled PTT; a subsequent teardown route event required explicit Recover.
- **Silent lifecycle:** `testSilentFirstPTTEndAndExplicitRecovery` passed using
  actual native capture and a silent fixture provider without ASR/cloud/reply.
  Release kept the operation active and native input muted; End recorded the
  engine stopped. Home/foreground left Disconnected, End safely handled the
  finished worker, and explicit Recover returned Ready with an empty transcript.
- **Idle privacy:** once-only readiness and both LAN/microphone denial with
  explicit recovery passed on this phone. These public resource reset/re-prompt
  cases used no Start or audio and do not establish active permission revocation.
- **Controlled TCP loss:** both fixture-loss cases passed on the actual phone/LAN
  with the three-second driver. Capture loss closed at the first admitted
  480-sample input frame, then discarded/aborted it without commit/output.
  Playback loss closed after an accepted 960-sample prefix of a 24,000-sample
  fixture output; the old output was aborted, never reported complete. Each
  normal fixture rebound the same endpoint; explicit Recover returned empty idle,
  followed by fresh Start/End. These are controlled Host closes with deterministic
  media, not Wi-Fi/packet loss, ASR or actual Training drill recovery.
- **Fresh Training after Host loss:** `testTrainingFallonLossThenFreshBriefing`
  passed against real Training/OpenAI. After native clearance output completed,
  the operator terminated only the owned Rio Host and restarted it at the same
  endpoint. The client retired empty with Start/PTT disabled; explicit Recover
  returned empty Training idle. Explicit Start and acoustic Begin then produced
  one fresh initial briefing, without prior readback/completion, before End.
  The new briefing completed 361,200 native output samples. Each acoustic input
  followed fresh admitted PCM. This state-recovery trial adds no independent
  subjective audibility or Mac-recording claim and establishes Host-crash TCP
  closure, not Wi-Fi/blackhole behavior.

Both VP nodes and AGC reported enabled; only admitted PTT unmuted native input,
release muted each turn, and Fallon used the same warmed graph across its three
turns. These observations do not quantify AEC, noise suppression, gain quality or
latency. The setup route exception retained exact physical identity and settled
facts for the owned raw-input channel transition; no general route or End
exemption was used.

Device Hub physical screen interaction was off throughout both acoustic trials
and on only for idle inspection before/after. This is Apple's Device Hub access
conflict, distinct from consumer iPhone Mirroring. Mac speaker volume was 56.25%,
Mac microphone gain 44.31%, and the phone's observed VoiceChat output volume was
0.7 for General and 1.0 for all three Fallon replies. The Mac speaker was muted
after each stimulus so the audible reply could be
attributed to the phone. The General Mac microphone recording had low energy
and a shorter actual duration than requested; no automated intelligibility claim
is made for either trial. Audibility rests on the operator's explicit
confirmation. Metadata-only Host observation called the original input/playback handlers unchanged and recorded
accepted first frames and terminal acknowledgements; it did not inject PCM or
replace the provider/session policy. These were synthesized acoustic stimuli,
not human pilot input.

Subsequent self-paced lock and Siri checks used the same signed native app,
normal General/OpenAI Host, Device Hub interaction off and no spoken stimulus.
The operator confirmed each action and reopened Kiki. Both runs admitted an
actual first 480-sample native frame before scene retirement and recorded the
engine stopped afterward. For lock, release muted input before scene deactivation;
this qualifies retirement of the warmed graph, not an unmuted microphone at the
exact scene transition. For Siri, capture began with both VP nodes/AGC enabled
and native input unmuted, then `UISceneWillDeactivateNotification` retired media.
No dedicated AVAudioSession interruption callback was observed. The recorded
scene-retirement-to-engine-stop intervals were approximately 29 ms for lock and
79 ms for Siri; these observations are not latency guarantees.

Both post-return inspections showed Disconnected/Unknown, an empty transcript
and disabled Start/PTT without automatic resumption. A subsequent explicit
idle-recovery test returned Ready with an empty transcript without Start or
capture. Earlier pre-cue and expired-window lock attempts remain excluded, as
does manual repeated PTT against the no-reply fixture; those observations prove
neither a production microphone failure nor a General repeat-turn pass.

Headset route qualification is explicitly deferred. Siri-triggered scene
retirement does not establish dedicated audio-interruption callback handling on
physical hardware. Controlled TCP-close results do not establish Wi-Fi blackhole
or dynamic packet-loss behavior. The physical gate, issue acceptance and
milestone closeout remain incomplete.

The client declares microphone and local-network purposes in
`crates/kiki-desktop/Info.ios.plist` and handles microphone permission denial
using Apple's [record-permission API](https://developer.apple.com/documentation/avfaudio/avaudioapplication/requestrecordpermission(completionhandler:)).
Qualify LAN permission denial/revocation on real hardware: Apple's
[local network privacy guidance](https://developer.apple.com/documentation/technotes/tn3179-understanding-local-network-privacy)
explains that initial background access cannot prompt and simulator behavior does
not qualify physical privacy handling. Denial must leave capture and Start unavailable
with actionable recovery; permission restoration alone cannot start an operation.

Qualify [audio route changes](https://developer.apple.com/documentation/avfaudio/responding-to-audio-route-changes),
[audio interruptions](https://developer.apple.com/documentation/avfaudio/handling-audio-interruptions),
and [foreground resignation](https://developer.apple.com/documentation/uikit/uiscenedelegate/scenewillresignactive(_:)),
including background and lock. Kiki's foreground-only policy requires stopping
media and attempting graceful End while runnable; Host deadlines cover undelivered
cleanup. Returning foreground, restoring a route or permission, and reconnecting
must remain idle until explicit recovery and Start. This recovery policy is
Kiki's requirement; Apple documentation supplies platform integration constraints.
None of these physical iOS/LAN/permission/route/OS-interruption/lock scenarios is
claimed complete by the Mac loopback record.

A physical run must record Mac/device model and OS build, app revision, Host
mode and numeric bind/destination, route, permission state, provider/voice setup,
stimulus method, observed outcome and limitations. Begin with built-in iPhone
microphone/speaker. Verify General and a complete Fallon initial call, clearance,
correct readback and completion. Then exercise microphone and LAN denial/recovery,
route change, OS interruption, background/lock/foreground and network loss during
capture and playback. Confirm media stop, idle recovery and an explicitly fresh
drill without prior clearance/evaluation. Preserve the Host when ending only the
client; stop only test-owned processes. Until these observations exist, the
physical gate, issue acceptance and milestone closeout remain incomplete.
