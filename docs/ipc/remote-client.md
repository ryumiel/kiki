# Remote client transport

## Scope and authority

The macOS and iOS Rust/Tauri clients can attach to Rio over a TCP byte stream carrying the
unchanged native-client v2 NDJSON protocol. This guide owns network setup and
access, including the [protected iPhone v3 route](#iphone-v3-on-a-paired-rio-host).
The [message schema](../../contracts/native-client.schema.json) owns v2
messages; the [shared profile](../../contracts/native-client-v2.json) owns version,
audio and wire limits. Its transport/path fields apply only to Unix. The
[remote binding metadata](../../contracts/remote-client-v2.json) references that
profile and owns TCP defaults and trust declarations. The
[shared lifecycle guide](native-client.md) owns ordering, admission, accounting,
deadlines and bounded delivery. The [remote spec](../specs/remote-client-voice-session.md)
owns behavior and remaining physical qualification.

## Access and configuration

The v2 TCP route uses plaintext without peer authentication or encryption. A configured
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
  Explicit transport settings require `RIO_CLOUD_SOURCE=kiki_frontend`.
- TCP defaults to `RIO_REMOTE_LISTEN=127.0.0.1:7202`. Use numeric IPv4 or bracketed
  IPv6 with a nonzero port. A specific nonloopback bind additionally requires
  `RIO_REMOTE_ALLOW_LAN=1`; this opt-in does not authenticate LAN peers.
- Rio rejects empty/unknown transport, DNS names, malformed/zero ports, wildcard
  binds (even with opt-in), remote settings with Unix, and invalid opt-in values.
  These checks precede provider or endpoint allocation. Occupied binds fail.
- The legacy qualification worker uses Unix when `KIKI_RIO_CLIENT_ENDPOINT` is absent.
  The macOS Frontend default checks for a verified managed Rio. For the explicit TCP fixture, set a numeric destination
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
Its mobile entry allocates no desktop runtime services. Use the protected
iPhone route for General. The native media owner handles capture, playback and
foreground retirement. Capture begins after acknowledged PTT. The app requests
no background audio entitlement. [Native media owner](../../crates/kiki-desktop/ios/DeviceMedia.swift)

The [qualification summary](#physical-ios-qualification-summary) records the
observed device configuration and remaining limits. Build, signing and
installation are prerequisites, not evidence of working voice input/output.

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
resolve that prerequisite before relying on the resulting linkage. The [dependency build implementation](https://docs.rs/crate/swift-rs/1.0.8/source/src-rs/build.rs)
owns export detection and repair.

Repository and desktop npm dependencies and Rust targets
`aarch64-apple-ios` and `aarch64-apple-ios-sim` must already be installed. No new iOS plugin or provider
credential belongs in the app. The Tauri-generated Apple project scaffolding is
checked in under `crates/kiki-desktop/gen/apple`. From the repository root, build
the packaged simulator app:

```bash
npm exec --prefix desktop -- tauri ios build --debug --target aarch64-sim --ci
```

For unsigned Simulator compilation/linking, append `--no-sign`. That build does
not establish signing or installation qualification.

The [Apple CI workload](../ci/pipeline-architecture.md#apple-qualification-workload)
records this unsigned app build separately from the library-test link command
and macOS native execution. It verifies the selected SDK/runtime but does not
boot the Simulator. Its application lifecycle smoke checks native macOS
bootstrap and owned exit; it supplies no iOS execution or physical-media proof.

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

For General, pair the iPhone with the protected LAN host and follow the
explicit audio and recovery steps. Grant local network and microphone
permissions when prompted. The app uses system audio routes, including the
built-in microphone and speaker. A saved endpoint waits for explicit connection,
and invalid endpoints leave the current attachment untouched.
[Protected iPhone setup](#iphone-v3-on-a-paired-rio-host)

### Legacy iPhone TCP compatibility

An existing configured DCS or Fallon Training deployment that requires the
TypeScript gateway can still use its numeric `tcp://` LAN endpoint on a trusted
network. Rio selects the conversation mode. Use **Connect / Recover** to create
a fresh idle attachment, then choose **Start**. Foreground loss retires local
media. After returning, explicitly reconnect and start a fresh operation.

To restart that host from its checkout, install its locked dependencies with
`npm --prefix rio ci`. Keep the existing host's data directory and absolute
`RIO_CODEX_AUTH_PATH`. DCS uses the configured Core endpoints and IPC token.
Fallon Training also needs the configured [MLX role voice provider](../../rio/README.md#mlx-role-voice-setup).
Stop the previous host before reusing its address. From the repository root,
set `RIO_REMOTE_LISTEN` to the host's existing numeric LAN address and port,
then run the following command with `dcs` or `training` as the mode:

```bash
RIO_CLOUD_SOURCE=kiki_frontend RIO_PROVIDER=openai RIO_CONVERSATION_MODE=dcs \
RIO_CLIENT_TRANSPORT=tcp RIO_REMOTE_ALLOW_LAN=1 RIO_REMOTE_LISTEN="${RIO_REMOTE_LISTEN:?set the existing LAN address and port}" \
npm --prefix rio run dev
```

Hosts using formatted development logs can use `npm --prefix rio run dev:pretty`.
For a host previously launched from compiled output, run
`npm --prefix rio run build` and then `npm --prefix rio start` with its existing
environment. Keep the same launch method so development and installed data
paths retain their original meaning. On the iPhone, select the saved numeric
`tcp://` endpoint, **Connect / Recover**, verify the mode and readiness, and choose **Start**.

[Legacy TCP access and configuration](#access-and-configuration)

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

The [Rust audio-status type](../../crates/kiki-desktop/src/audio_status.rs)
and [frontend observation code](../../desktop/src/core/audioStatusObservation.ts)
own the local command/event shape and subscription behavior. The
[native implementation](../../crates/kiki-desktop/ios/DeviceMedia.swift) owns
collection, scheduling and stale-observation rejection. These observations are
not Rio wire messages or media admission signals. See the
[module tests](../../crates/kiki-desktop/src/README.md#ios-client-and-native-media)
for software checks; displayed metadata alone does not qualify physical audio.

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
identifier is committed. The existing connected cases exercise the legacy v2
route. Set `KIKI_UI_ENDPOINT` to the numeric `tcp://` address and port of the
legacy fixture or TypeScript Host, then run one explicitly selected case.
[Legacy iPhone TCP compatibility](#legacy-iphone-tcp-compatibility)

```bash
TEST_RUNNER_KIKI_UI_ENDPOINT="$KIKI_UI_ENDPOINT" \
  xcodebuild test-without-building -xctestrun "$KIKI_UI_XCTESTRUN" \
  -destination "$KIKI_UI_DESTINATION" -parallel-testing-enabled NO \
  -only-testing:KikiClientUITests/ClientIdleUITests/testGeneralAudioTurn
```

The command above is one representative case. The complete test selectors,
environment inputs and assertions live in
[ClientIdleUITests.swift](../../crates/kiki-desktop/ios/UITests/ClientIdleUITests.swift).
Use `platform=iOS Simulator,id=...` or `platform=iOS,id=...` for the destination.
`TEST_RUNNER_` forwards configuration to the runner, not the subject app. Select
one case deliberately: permission cases reset Kiki's protected resource, and
connected cases can start capture/playback. A skipped or zero-test invocation
establishes no result.

For physical acoustic tests, keep Device Hub screen interaction off during
capture. [Apple documents the camera/microphone access conflict](https://developer.apple.com/documentation/xcode/interacting-with-your-app-in-device-hub).
Inspect status before or after the trial instead. Simulator tests can check UI,
protocol and synthetic media behavior; they cannot establish the physical
phone's route, acoustics or Local Network privacy behavior.

The requested PTT gesture is not proof that capture was admitted. Correlate a
fresh native `capture_started` marker with the current run before supplying
speech, and record its overlap with release. A new transcript and a playback
completion record still require separate listening confirmation for audibility.
Training checks use the [Fallon lesson](../specs/radio-training-fallon-departure.md)
and require a fresh response for each turn; they do not replace Host-owned grading.

Read native diagnostics in Apple Console by selecting the connected phone and
filtering `KIKI_MEDIA_PREPARE`. For a Simulator, set `KIKI_UI_SIMULATOR` to its ID:

```bash
xcrun simctl spawn "$KIKI_UI_SIMULATOR" log show --last 5m --style compact \
  --predicate 'subsystem == "com.kiki.desktop" AND eventMessage CONTAINS "KIKI_MEDIA_PREPARE"'
```

The [native source](../../crates/kiki-desktop/ios/DeviceMedia.swift) defines the
records. Correlate owner and capture identity rather than treating a historical
marker as current readiness. Logs omit speech and PCM. Route, volume, mute and
graph flags distinguish reported state; they do not measure intelligibility,
DSP quality or acoustic audibility.

### Deterministic production Rio gateway for iOS

This fixture reproduces the legacy v2 media and lifecycle checks. For
credential-free General testing on the protected route, use a test-owned Go
Rio profile with the deterministic provider. [Protected deterministic Rio](../../kiki-rio/README.md#protected-deterministic-rio)

Start the legacy test-owned fixture with:

```bash
npm run test:legacy-ios-host
```

The [fixture Host implementation](../../rio/tests/sim/ios-host.ts) owns its
options, observations and cleanup; its
[automated companion](../../rio/tests/e2e/ios-host.test.ts) owns the assertions.
It prints an ephemeral loopback TCP endpoint for the Simulator and uses the
production gateway/session with a deterministic provider. It returns fixture
text and a tone, not speech recognition or a real General/Fallon conversation.
Input-energy observations distinguish digital silence from nonzero signal,
not intelligibility or acoustic source identity.

To reproduce the legacy fixture on a physical phone, use a free port and a
numeric LAN address owned by the Mac. For example, with `FIXTURE_PORT` set to an
unused nonzero port:

```bash
RIO_REMOTE_LISTEN="192.168.1.20:${FIXTURE_PORT}" RIO_REMOTE_ALLOW_LAN=1 \
  npm run test:legacy-ios-host -- --lan --lose-capture
```

This is a representative invocation; the source linked above defines all
options. The explicit LAN opt-in prevents inherited settings from exposing a
loopback fixture accidentally. Use a separate test-owned listener, never replace
a user's Rio service, and stop only processes started for the test.

For a controlled loss check, require the Host's media-boundary observation and
client retirement, then start a fresh normal fixture and explicitly Recover/Start.
A timed process shutdown alone does not establish overlap with capture/playback.
Actual-phone fixture runs can establish the observed LAN and native-media
boundary, but not cloud dialogue, Training recovery or arbitrary Wi-Fi failures.

## Run v3 on one Mac

Start the [Go Rio listener](../../kiki-rio/README.md#build-and-run) on a numeric
loopback address. In the macOS Frontend, enter `tcp+v3://127.0.0.1:7202` in
**Rio Host**, using the address and port printed by Rio, then select
**Connect / Recover**. Bracket an IPv6 loopback address, for example
`tcp+v3://[::1]:7202`.

Use **Start** for a new conversation and **End** to end it explicitly.
Connect / Recover and quitting the app detach the v3 Frontend. See the
[v3 lifecycle](rio-voice-v3.md) for recovery behavior by mode.

## iPhone v3 on a paired Rio host

Use a Rio host that supports protected LAN pairing and voice. In **Rio Host**,
enter the protected LAN address and port reported by `kiki-rio lan-status`
or `kiki-rio lan-enable`, such as `192.168.1.20:7202`. Choose **Pair with Rio**
and enter the one-time code from `kiki-rio pair-code` in the native prompt.
The client uses the [protected v3 entry](rio-voice-v3.md#protected-entry).

If an updated Rio reports that the iPhone pairing needs a fresh code, choose
**Pair with Rio** and enter a new code for this installation. The app retains its
local settings and prompts.

After initial pairing, use **Connect / Recover**. Connection and authentication
failures keep recovery on the protected v3 path. If Rio changes address,
enter the new address. The app remembers it after authenticating the same Rio
identity. An identity change stops the protected connection. Verify the new
host before pairing again with a fresh code.

If pairing was interrupted and Rio moved, enter its new address and choose
**Pair with Rio** with a fresh code from that host. The app first tries to
recover the pending registration. It uses the fresh code to register if Rio
rejects the pending credential.

Choose **Enable audio** when ready to use the microphone and speaker. The
connection can report Rio's current operation before iOS audio is enabled.
Use **Start** to open a new operation and **End** to close one explicitly.
Leaving the foreground retires local media and detaches. On return, choose
**Connect / Recover** to see Rio's current state. The v3 lifecycle defines
which modes retain their operation across detachment.

## Run on one Mac

For the supported service use [Run v3 on one Mac](#run-v3-on-one-mac). The root commands `npm run test:legacy-offline-native` and `npm run test:legacy-offline-remote` still start a TypeScript v2 peer for compatibility qualification.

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
npm run test:legacy-offline-remote
npm run test:legacy-offline-native
npm run validate:docs
```

The [package scripts](../../package.json) invoke the same actual-peer runner;
`test:legacy-offline-remote` adds `--tcp`, while `test:legacy-offline-native` uses Unix.
The [offline runbook](../../rio/README.md#offline-native-client-qualification)
owns prerequisites, build preparation and evidence details. Deterministic fixture
conformance is completed for TCP and retained Unix: gateway, session, worker,
mode/readiness, Start/PTT/End, playback accounting, competition, malformed/oversized
input, stale identities, bounded loss/pressure and fresh recovery. Fixture media
does not establish physical audio.

### Shared shell on macOS and iOS

Use the repository-pinned toolchain and install the root and desktop
dependencies. Run the software preparation checks and record their result for
the candidate. The native scenarios also require an unlocked Mac session, an
owned Simulator and a debug app built from the candidate under test.

```bash
npm run validate:macos-preparation
cargo build --locked -p kiki-desktop --bin kiki-desktop
bash scripts/apple-shell-probe/run.sh "$PWD/target/debug/kiki-desktop"
```

Pass the executable from your actual target directory if Cargo uses an override.
The [macOS probe](../../scripts/apple-shell-probe/run.sh) owns its Rio gateway,
local frontend server, app and data directory. It runs the normal shell in
WKWebView and inserts its timing hook in Vite's test-only transform around the
real IPC call. It holds a read **reply at the consumer** while the gateway
publishes two later revisions. Compare the hold timestamps in `web.log` with
the transcript sends in `host.log`. The final marker and exact large transcript
must render on the original subscription, and only one read may be in flight.
The probe records that the idle Rio Client requests neither an operation nor
PTT before explicit Start. It checks cancellation before Begin and explicit
recovery. macOS audio status does not expose allocation metadata. The
[Integration role coverage](../../desktop/src/__tests__/deploymentComposition.test.tsx)
checks the passive Integration surface separately. The Reserve and Begin
times are observations in milliseconds under the existing command budgets.

The legacy iOS connected lifecycle probe uses its own v2 loopback TCP fixture.
Install the candidate's packaged Simulator app on an owned, booted Simulator
with microphone access. [Connected lifecycle probe](../../scripts/apple-shell-probe/ios-run.sh)

```bash
bash scripts/apple-shell-probe/ios-run.sh "$KIKI_UI_SIMULATOR"
```

The probe uses LLDB to submit Connect and click Start in the shipped WebView.
It then switches to Settings and back using Simulator app activation.
Expect the same PID, a disconnected and inactive shell, and no additional
TCP connection, `hello`, `start`, `ptt_press` or `ptt_release` at the fixture
Host. An End can appear as the existing attachment retires. The probe terminates its
app instances, stops the Host, and reports the output directory. Shut down
the owned Simulator. Retain the commit, build hashes, OS/runtime, toolchain,
commands, outputs and teardown with the qualification record.

On candidate `906f7894`, macOS WKWebView rendered 19-byte and 12,170-byte
fixture replies and converged to the final marker under one subscription.
The iPhone 17 Simulator (iOS 26.5, Xcode 27.1) kept the same PID across an
OS background/foreground transition while a General operation was active.
The Host recorded retirement and no new handshake, Start or PTT.

The [#565](https://github.com/ryumiel/kiki/issues/565) Simulator run verified
passive hydration on cold launch, foreground return, and document reload with
the WebView visible and unfocused. Reload replaced the native document ID
and the successor rejected reads using the retired subscription. Simulator
coverage is limited to software and fixture behavior. [The desktop transition](https://github.com/ryumiel/kiki/issues/519) tracks
which post-B iPhone routes the existing physical results cover. Future client
changes qualify affected routes on their own candidate builds.

### iOS software verification

The [backend test procedure](../../crates/kiki-desktop/src/README.md#ios-client-and-native-media)
owns native build/run commands. The
[Rio package scripts](../../package.json) and
[actual-peer runner](../../rio/tests/sim/native-client.ts) define the automated
TCP/Unix checks. Consult those tests for the current cases and assertions rather
than treating a recorded test count as coverage.

Keep evidence types separate:

- Shared codec and gateway tests exercise the production protocol with fixture
  device/provider stimuli.
- Native harness tests cover software media behavior; synthetic graph tests do
  not establish actual Voice Processing capability. SDK callback tests use a
  real output engine but do not certify acoustics.
- Simulator app tests exercise the UI and integration path. Host microphone
  permission is separate from the simulated app's permission.
- Physical qualification requires the actual phone, LAN and audio routes.

Common-media refactoring is covered by software tests, silent Simulator output
and a physical Bluetooth disconnect/recovery trial. The General and Training
acoustic observations below were not repeated after that refactoring.

The tested iOS 26.5 and 27.0 Simulator runtimes did not provide usable native
Voice Processing mute/AGC readbacks. Treat capability failure as unavailable
media, not a reason to bypass the production guard. A microphone-declared bundle
and permission are prerequisites for capability probes; a bare executable's
permission failure is not a DSP diagnosis.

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

### Physical iOS qualification summary

These historical observations cover the legacy v2 TCP route. The recorded
configuration used an iPhone 12 mini (iPhone13,1), iOS 27.0.1
(24A446), and an Apple Silicon MacBook Air with macOS 26.6.2 (25G83) and Xcode
27.1 (27A9275). The phone used its built-in microphone and speaker on the same
trusted LAN as the production Rio Host. General used OpenAI; Training used
OpenAI with local MLX Kokoro role voice. Provider credentials and Training state
remained on the Host.

| Scenario | Observed result | Limit |
| --- | --- | --- |
| General | A Mac-spoken phrase entered through the phone microphone; a fresh reply was independently heard from the phone | Synthesized acoustic stimulus, not human pilot input or an intelligibility benchmark |
| Continuous Fallon | Briefing, clearance and correct-readback completion were heard across three turns in one operation | One built-in-route configuration; no DSP-quality or latency certification |
| Silent lifecycle | Release muted input; End stopped the graph; Home/foreground retired the attachment; explicit Recover returned empty idle | No audible response was required |
| Idle microphone/LAN privacy | Denial disabled admission; explicit recovery after restoration returned idle | Resource reset/re-prompt, not active permission revocation |
| Controlled TCP loss | Capture and partial playback loss retired media without stale completion; explicit recovery started fresh authority | Deterministic Host close, not Wi-Fi blackhole or dynamic packet loss |
| Training Host restart | Loss abandoned the drill; explicit Recover, Start and Begin produced a fresh briefing | No resumed prior clearance or evaluation |
| Lock | The warmed graph stopped and return remained disconnected until explicit recovery | Input release preceded scene deactivation |
| Siri | Scene resignation stopped admitted capture; return did not resume it | No dedicated audio-session interruption callback was observed |
| Bluetooth route change | HFP capture retired on headset disconnect, discarded pending input, and stopped the graph; explicit Recover admitted fresh built-in capture, playback and End | One headset disconnect; no headset speech-quality, insertion-during-capture or playback-route-loss certification |

Device Hub interaction was off during acoustic trials. The Mac speaker was
muted after each stimulus to distinguish the phone's reply, and the operator
confirmed audibility. Native completion, volume readings and low-energy Mac
recordings were not substituted for that confirmation. Detailed run evidence
belongs with [the implementation PR](https://github.com/ryumiel/kiki/pull/360),
not a commit-by-commit history in this guide.

### Physical qualification procedure

The [remote-client specification](../specs/remote-client-voice-session.md#qualification-boundaries)
defines acceptance. Record the paired device/OS versions, app and runner build
identity separately, Host/provider configuration, numeric LAN endpoints, route,
permission state, stimulus method, outcome and limitations in the qualification
report. Build identity establishes what was tested; it does not replace tests.

Use Apple's guidance for [Local Network privacy](https://developer.apple.com/documentation/technotes/tn3179-understanding-local-network-privacy),
[audio route changes](https://developer.apple.com/documentation/avfaudio/responding-to-audio-route-changes),
[audio interruptions](https://developer.apple.com/documentation/avfaudio/handling-audio-interruptions)
and [foreground resignation](https://developer.apple.com/documentation/uikit/uiscenedelegate/scenewillresignactive(_:)).
Select the corresponding public-UI test or perform the required physical action
manually. Confirm media stop, idle recovery and fresh authority; never interpret
restored connectivity as permission to resume old speech or drill progress.
Preserve the Host when ending only the client and stop only test-owned processes.

The scoped physical LAN qualification is complete. Bluetooth verification used
the same phone and Mac with the production TCP gateway/session and a deterministic
provider, without speech recognition. Voice Processing was enabled on both routes;
AGC was observed off on Bluetooth HFP and on for the built-in route. This establishes
route-loss retirement and explicit recovery, not headset acoustic quality or
broader device coverage. Keep wider qualification separate from this baseline.

### Physical iPhone and Windows voice handoff (protected v3)

Use this procedure to qualify one shared General conversation on an iPhone
Frontend and Windows Integration. The [v3 handoff protocol](rio-voice-v3.md#voice-handoff)
defines the roles, revisions and selection replies used below. Record the
procedure commit separately from the commits used to build the products.

#### Before the joint window

1. **Reserve the equipment and identify both builds.** Agree on a joint window
   (allow 35 minutes), check for overlapping phone or account use, and identify
   who can hear the physical output. Record the exact commit and tree, signed
   IPA digest, Windows Integration and Rio artifact identities, device model,
   OS, bundle ID, provisioning and selected audio routes. Check the phone's
   existing installations, microphone and Local Network access, and reachability
   of the test endpoint on the trusted LAN. Version and build numbers alone do
   not establish source identity.

2. **Match the PTT runner to the installed app.** The repository's
   [iPhone UI tests](../../crates/kiki-desktop/ios/UITests/ClientIdleUITests.swift)
   target `com.kiki.desktop`. A candidate signed for that ID can use the default
   target on a device where installing it is authorized and will not replace an
   operational app. For the signed #827 copy (`com.kiki.desktop.phase1825`),
   bind every app lookup in the test runner to that ID and verify the resolved
   target before launch. Record the runner build separately. Reuse the physical
   long-press gesture. The single-turn test ends its session, so use a handoff
   sequence that keeps the conversation open across the checks below.

3. **Qualify each installation separately.** Start the test-owned
   [protected deterministic Rio](../../kiki-rio/README.md#protected-deterministic-rio)
   and enable its test LAN endpoint. Verify the instance and endpoint. Issue one
   invitation at a time, submit it in the intended client's secure pairing field
   and verify enrollment. Use an authorized encrypted transfer bound to the
   instance and recipient, with decryption at input, or enter the displayed
   code directly. Keep plaintext codes out of chat, logs and screenshots.
   On iPhone, reopen the app and select **Connect / Recover** for the saved
   protected target. On Windows, select **Quit Integration**, then relaunch
   with the same isolated `KIKI_DATA_DIR` and
   `kiki-integration --protected-rio tls+v3://<numeric-address>:<port>`,
   substituting the saved numeric endpoint. For debug builds, start the
   loopback Vite assets as described in [Windows desktop roles](../getting-started.md#windows-desktop-roles).
   Record Windows lifecycle runtime readiness separately. For each client,
   verify authentication with its stored credential, attachment to the expected
   Rio and General Ready in the protected session.

4. **Complete one local physical turn per device.** In a separate preparation
   conversation, use the device's actual PTT, microphone and output with remote
   screen interaction off. On iPhone, hold PTT physically or with the bound
   XCUITest runner. After this turn's native `capture_started`, speak or play a
   known phrase into the microphone. Silence the stimulus speaker, release PTT
   and listen for the fixture reply. On Windows, verify physical TX4, the
   selected microphone and headset output. Dev TX4, SAPI and virtual PCM
   provide supplementary evidence. Record the route, capture, playback and
   listening result separately. The deterministic reply uses short, fixed PCM
   and supplies no acoustic transcription evidence.

5. **Close the preparation conversation.** Between runs, close test clients and
   collectors, disable the test LAN listener and stop test processes. Preserve
   the approved profile, valid test enrollments, stored pin and numeric endpoint
   for the next run. After restarting Rio, verify the new live instance ID and
   that the test owner controls the listener and profile. Reuse valid enrollments.
   Repeat only checks affected by a changed credential, endpoint, pin or audio
   route. On cancellation or final completion, revoke all test
   enrollments before stopping the fixture and releasing the equipment.

#### During the joint window

Reconnect both prepared installations to the same protected Rio and open a
fresh General conversation. Record its ID and each client's initial role and
voice revision. Keep remote screen interaction off during physical voice turns.

| Turn | Action | Expected result |
| --- | --- | --- |
| A (iPhone) | Establish iPhone ownership and media readiness. Open the conversation on Windows, then use iPhone PTT. | Opening the observer leaves ownership intact. The reply plays on iPhone and Windows stays silent. |
| B (Windows) | While idle, select **Use voice here** on Windows. Check the correlated reply, both roles and Windows media readiness, then use Windows PTT. | Windows owns the sole voice path. The reply plays on Windows and iPhone stays silent. |
| A (iPhone) | While idle, explicitly select iPhone again. Check the reply, roles and iPhone media readiness, then use iPhone PTT. | The reply plays on iPhone and Windows stays silent. Both clients retain the same conversation ID and ordered history across all three turns. |

For each turn observe both physical outputs **during the same reply interval**.
Record what was heard at each device, native media telemetry and any synthetic
input separately. Mark a route unobserved if nobody listened to it. Record
timestamps and a visible history marker on both clients across each transfer.
At completion or cancellation, perform the cleanup above and confirm test
ports and processes are released before returning the device/account window.

#### Evidence and failure diagnosis

For each [#827 acceptance item](https://github.com/ryumiel/kiki/issues/827)
and [shared conversation criterion](../specs/shared-rio-conversation.md),
record the build SHA, exact test or observation, and result. The case names
below refer to the [Go Rio tests](../../kiki-rio/internal/voice/voice_handoff_test.go),
[Windows direct transport fixtures](../../crates/kiki-runtime/src/ptt/event_loop/direct/writer_tests.rs)
and [Frontend transport fixtures](../../crates/kiki-desktop/src/client_transport.rs).

| Acceptance check | Existing component evidence | Product observation to record |
| --- | --- | --- |
| Joining or pressing inactive PTT preserves the owner. Explicit compatible selection transfers the sole voice path. | Go `TestSharedVoiceHandoffTransfersAndPauses` rejects observer media readiness. Frontend `shared_voice_handoff_requires_role_then_correlated_admission` checks role, reply and readiness. | Before the first transfer, press observer PTT and verify no capture or ownership change. Record the three physical turns, both output routes and ordered history. |
| Compatible and legacy participants negotiate handoff. | Go `TestSharedVoiceHandoffRequiresCompatibleOwner` and `TestSharedVoiceLegacyOwnerRecoversAndRefreshesExistingObserver` cover incompatible selection and legacy owner recovery. | Identify the version and role for each compatibility combination claimed. Mark unexercised product combinations unverified. |
| Busy input and busy reply each preserve ownership until a fresh idle selection. | Go `TestSharedVoiceHandoffBusyDoesNotQueueSelection` checks both reasons, rejection of a duplicate and acceptance of a fresh request. | Observe the reason shown to the requester in each interval and roles after idle. Mark a playback challenge unexecuted if the fixture reply is too short to exercise it. |
| Owner loss pauses voice until explicit recovery in the same conversation. | Go `TestSharedVoiceHandoffTransfersAndPauses` checks paused join and explicit recovery. Go `TestSharedVoiceHandoffLatePilotFinalIsHistoryOnlyOnce` covers late-final history. | Observe pause through reconnect, then select a device and verify a fresh turn and retained history. |
| The first voice client supplies General and DCS prompts. Joining, handoff and local edits preserve the snapshot. Observer restart resets history and preserves voice selection. | Go `TestSharedVoicePromptsStayPinnedUntilConversationRestart` checks prompt reuse and refresh. Windows `protected_voice_selection_checks_local_media_and_cancels_on_restart` and Frontend `shared_restart_is_bound_to_the_displayed_attachment_and_waits_for_the_ordered_event` check local restart handling. | Trace the initial prompt source and retained copy. Restart from the observer, check fresh history and unchanged owner, then verify the new first request supplies its prompts. Keep the combined scenario unverified until observed. |
| Handoff preserves the active drill, selected DCS Core and saved command provider. | Go `TestSharedVoiceHandoffKeepsAnAlreadyBoundCapability` checks the operation, Core and an already-bound call's providing peer. | Record drill continuity, selected Core and saved-command execution authority separately. Keep product-level preservation unverified without matching evidence. |

An automated run combining the two actual product transports has yet to be
verified. Keep outstanding physical criteria open until observed on the candidate.

Diagnose the first missing or failed event in order: fixture identity and
enrollment, active attachment and conversation ID, role/revision and selection
reply, local media readiness and capture, Rio turn and reply PCM, playback
route and listening. Record the native error when available and mark dependent
checks unobserved. A failed capture cannot establish capture-time rejection.

#### Windows protected voice diagnostics

Windows Integration can emit local metadata for a protected v3 session. It is
off by default. Close the existing Integration instance before launching the
test instance so it inherits these process environment variables. Use the
normal protected target and a local directory reserved for the test.

```powershell
$env:KIKI_PROTECTED_VOICE_TRACE = [guid]::NewGuid().ToString("N").Substring(0, 8)
$env:KIKI_LOG_DIR = Join-Path $PWD ".ephemeral/protected-voice-logs"
$env:RUST_LOG = "warn,kiki_protected_voice=info"
# Launch Integration with the usual --protected-rio target for this test.
```

The trace requires an eight-character lowercase hexadecimal run tag and an
absolute log directory. In the local diagnostics, select the records with that
run tag. Connection numbers and operation aliases correlate records within the
process. Operation alias 0 means no known active match. The elapsed time is
monotonic within each connection. The records contain no raw operation IDs,
audio, transcripts, device IDs, addresses, or pairing data. Keep full logs local.

| Observe | How to interpret it |
| --- | --- |
| `hello`, `role`, `voice_selection`, `media_ready_ack` | Check negotiation, the role revision, whether selection was confirmed, and whether media was admitted. |
| `idle_capture`, `local_start`, `start_reply` | Separate an unavailable or silent capture from recognizer output, exact phrase match, the score threshold, and Start queueing or rejection. |
| `input_grant`, `input_first_frame_submitted`, `input_commit_reply` | Compare the submitted sample count to the count confirmed by Rio at commit. |
| `output_done`, `qualified_drain`, `playback_complete_submitted` | Compare received and declared output samples with local playback completion. Use endpoint measurements or listening to verify the physical route and audibility. |

To verify the default protected transport and the synthetic trace cases on
Windows, leave the opt-in unset and run
`cargo test --locked -p kiki-runtime ptt::event_loop`. After a diagnostic
session, exit the test instance and clear the test environment variables or
close the PowerShell session.
