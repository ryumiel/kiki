# UI Desktop Module

## Purpose

Tauri GUI entry points and platform integration layer. On desktop this crate is the
product shell around the [shared desktop assembly](../../kiki-desktop-app/README.md).
The product crate owns the executable targets, Tauri build configuration and
bundle inputs. The shared assembly owns desktop bootstrap, tray and window
lifecycle, Tauri commands, and frontend event wiring. The iOS library entry
provides the remote Rio client and builds without the shared desktop assembly.

Responsibilities:
- Tauri window and system tray lifecycle
- Tauri IPC surface over runtime audio, PTT, process, status, and test-recognition services
- desktop-only configuration and environment editing commands
- preview and VR command forwarding on Windows
- Tauri event-bus / UX event bridging
- early deployment composition and private Rio client attachment, device media and presentation

The [Apple qualification workload](../../../docs/ci/pipeline-architecture.md#apple-qualification-workload)
owns CI invocation and diagnostic handling. macOS native tests use this crate's
binary harness; the iOS library-test target supplies separate unsigned compile/link
evidence. Existing offline peer journeys do not substitute for packaged app
startup/cleanup proof, and neither route establishes physical audio behavior.

## Quickstart

From the repository root, follow the [desktop prerequisites](../../../docs/getting-started.md)
and run `npm exec --prefix desktop -- tauri dev`. Use the
[native checks](#native-test-diagnostics) for role and lifecycle verification.

## Embedded frontend assets

`build.rs` generates the Tauri context once per package build. The desktop
product and its native test harness create the context with
`tauri_build_context!` and pass a factory to the shared assembly. The iOS
library creates its own context within this package. Tauri's build-script
context generator watches the frontend distribution directory so asset
membership changes regenerate the included context.

Build the complete frontend before native compilation and keep it unchanged
until compilation finishes. Raw Cargo builds do not run Tauri's
`beforeBuildCommand`; follow the [desktop build guidance](../../../desktop/README.md#quick-start).
Compiler caching remains supported; a broad cache purge is not required.
The `embedded_scripts_match_current_frontend_bundle` test checks embedded script
decoding and current bundle bytes with `tauri/custom-protocol` enabled, without
starting a WebView. Actual stock script responses and UI mounting require
separate native verification.

After producing the frontend bundle, run the focused check from the repository
root with `cargo test --locked -p kiki-desktop --bin kiki-desktop --features tauri/custom-protocol embedded_scripts_match_current_frontend_bundle`.

## Public API / entry points

[Desktop assembly](desktop_app.rs) registers commands by role. The examples
below describe their ownership. Check that registry for the active surface.

### Deployment and Rio client presentation

The approved [application behavior](../../../docs/specs/application-roles-and-lifecycle.md)
and [state handoff](../../../docs/ipc/integration-admin.md) describe the
shared state model. [Client commands](client.rs) subscribe with
`subscribe_native_state`, fetch a snapshot with `read_native_state` and release
the subscription with `unsubscribe_native_state`. The [publisher](client_state.rs)
emits `NativeStateInvalidation` for the document identity. Read a fresh
envelope for that identity before rendering changes.

Deployment commands expose the running composition, configuration errors and
restart state. The legacy client controls return worker snapshots. The
[scoped WebView voice command](../../../docs/ipc/native-client.md#webview-voice-effects)
returns a reservation or confirms admission or cleanup. Both use typed command
errors. [bootstrap.rs](bootstrap.rs) and [client.rs](client.rs) own the command
declarations.

Client/error compositions admit only bootstrap, client (client composition only),
window and diagnostic commands. Runtime-only commands receive a typed denial
before `AppState` extraction.

The [client snapshot](client.rs) projects Rio's accepted handshake mode and Core
applicability through the registered TypeScript mirror. Mode is unknown before
authorization and after loss. [ClientView](../../../desktop/src/components/ClientView.tsx)
shows General Core actions as not applicable and preserves DCS action feedback;
neither UI nor Rust local readiness consumers infer General from absent Core.
The [socket worker](client_transport.rs) selects the Voice v4 route
through [client_endpoint.rs](client_endpoint.rs); the
[remote guide](../../../docs/ipc/remote-client.md) owns configuration, trust and
separate qualification. All routes share the bounded worker and device owner.
The worker orders device calls and wire writes. Its [input state](client_input.rs)
tracks press admission and advances the upload cursor after each queued frame.
Its [output state](client_output.rs) buffers pending samples and derives playback
receipts from the device cursor for the active output.
The worker grants initial Start after matching
handshake and acknowledged device readiness, independently of Core and before
provider operation readiness. Start and reattachment do not capture audio.

Provider failure/retirement guidance points to Rio configuration, credentials
and connectivity; media failures point to microphone permission and devices.
Ordinary provider status cannot hide revoked local media readiness. Operation
loss stops owned media. Recover Rio's current state and Start only when idle.
The [desktop module](../../../desktop/README.md#rio-client-mode) owns the operator
run guidance. Production transport peer fixtures cover General/DCS controls and
recovery; device fixtures and frontend tests establish software behavior only.
Physical General qualification remains a separate scope.

### iOS client and native media

The [mobile library entry](lib.rs) initializes only client state and commands.
Target-specific Cargo dependencies exclude desktop runtime/process/tray services.
The shared [worker](client_transport.rs), [endpoint validator](client_endpoint.rs)
and [codec](native_client.rs) retain protocol, identity, bounded FIFO, deadline
and retirement authority. The [iOS device adapter](ios_media.rs) implements the
same worker-facing media operations as macOS. Both adapters use
[media_policy.rs](media_policy.rs) for operation/use admission, converted-PCM
framing and counts, playback accounting, deadlines and finalization. The iOS
adapter drains bounded generation-qualified native events through the synchronous
C ABI compiled from [DeviceMedia.swift](../ios/DeviceMedia.swift), then reconciles
the contiguous completion prefix in Rust. Swift owns engines, converters,
observers, native memory and independent PCM/event retention bounds; Rust never
lends a pointer beyond a synchronous call. JavaScript receives snapshots, never
microphone PCM.

For [protected iPhone v4](../../../docs/ipc/remote-client.md#iphone-v4-on-a-paired-rio-host),
the [iOS profile](ios_rio_profile.rs) owns staged and active pairing state. Its
[native bridge](../ios/ProtectedRio.swift) receives the one-time code and keeps
credentials in the non-synchronizing, device-bound Keychain. An app-container
installation ID scopes the distinct credential and routing identity items.
A fresh installation creates its own ID and an app update reuses the existing
ID. On desktop, [device identity](device_identity.rs) shares the routing ID
under the OS account's non-roaming application data while
[pairing profiles](desktop_rio_profile.rs) keep the credentials per installation.
The [connector](protected_rio.rs)
hands the same authenticated TLS stream to the common v4 worker. The WebView
passes the host address and presents explicit pairing and audio actions.

Capture keeps one converter through release and checks callback format, sample
time continuity, capture epoch and capacity before admitting samples. Stop
capture fences its epoch separately from output completion generations. Playback
advances only a contiguous prefix of `dataPlayedBack` completions. Native route,
interruption, foreground and engine loss silence media before signaling urgent
worker retirement. Permission callbacks can update preparation only; no callback
can Start or restore a retired operation. Connect/Recover replaces resources and
attachment explicitly; only the validated endpoint is persisted. For protected
Rio, Enable audio carries the attachment shown when the user clicks. The worker
checks that attachment and Swift rechecks its foreground authority before
activating the audio session.

Admitted iOS media shares one lazy Voice Processing engine. Connect starts no
engine and installs no input tap. Native input mute must be verified before
player/tap use; output-only use remains muted/tap-free, and acknowledged PTT alone
opens ingress. Release mutes before removing the tap, without stopping pending
output; cancellation does not stop admitted input. After first admitted media,
the muted, tap-free idle graph stays warm until End or retirement. Native mute is
not hardware-off. The remote guide distinguishes observed capability limits
from synthetic lifecycle coverage.

[Passive audio observation](audio_status.rs) owns the local `AudioStatusSnapshot`
DTO, `get_audio_status` command and `audio-status-changed` event. Swift observes
system metadata and current owned-graph flags without creating/starting media;
the [panel](../../../desktop/src/components/AudioStatusPanel.tsx) subscribes before
its initial read and discards stale work. Non-iOS builds report unsupported.
The [remote guide](../../../docs/ipc/remote-client.md#passive-audio-status) owns
field caveats, observation lifecycle and qualification limits.

The [native test entry point](../ios/MediaTests.swift) owns available selectors;
[DeviceMedia.swift](../ios/DeviceMedia.swift) owns their assertions. Choose a
metadata-only case when inspecting observation without audio IO. Synthetic
owner tests and actual SDK capability probes establish different things; neither
is physical acoustic qualification.

The [remote guide](../../../docs/ipc/remote-client.md#ios-build-install-and-run)
owns build/install/run and recorded qualification. Focused tests, from repo root:

```bash
# Same production codec/worker on macOS; fixtures replace device/provider stimuli.
cargo test -p kiki-desktop --bin kiki-desktop --no-default-features
npm run test:v3-offline-protected
# iOS library tests (build, then run the emitted executable on a booted simulator).
cargo test -p kiki-desktop --lib --target aarch64-apple-ios-sim --no-default-features --no-run
```

Run the emitted iOS test executable with `xcrun simctl spawn booted EXECUTABLE
--skip export_bindings`; binding-export writers need a source working directory
and are checked separately by repository codegen validation. These iOS tests
consume shared positive/negative fixtures through the production codec and check
client/endpoint readiness without claiming physical media. Native Swift tests
exercise real AVAudioConverter and bounded capture/playback ledgers using
synthetic buffers. The default harness also starts a real output-only SDK engine
for cancellation and live played-back callbacks using silent PCM; it opens no
microphone and requires a booted Simulator with working audio output. Ledger
guard tests use real engines in offline manual-rendering mode. Build and run
them without installing an app:

```bash
mkdir -p target
xcrun --sdk iphonesimulator swiftc -D KIKI_MEDIA_TESTS \
  -target arm64-apple-ios26.0-simulator \
  -sdk "$(xcrun --sdk iphonesimulator --show-sdk-path)" \
  crates/kiki-desktop/ios/{DeviceMedia,ProtectedRio,MediaTests}.swift \
  -o target/kiki-ios-media-tests
xcrun simctl spawn booted "$PWD/target/kiki-ios-media-tests"
xcrun simctl spawn booted "$PWD/target/kiki-ios-media-tests" ingress-gates
xcrun simctl spawn booted "$PWD/target/kiki-ios-media-tests" preparation-authority
xcrun simctl spawn booted "$PWD/target/kiki-ios-media-tests" shared-graph
for scenario in positive gap overlap timestamp rate frames format capacity late; do
  xcrun simctl spawn booted "$PWD/target/kiki-ios-media-tests" "$scenario"
done
```

The commands above are representative examples. Consult the linked test entry
point and source for the complete selector set and asserted invariants. Synthetic
shared-graph fixtures do not qualify native DSP or permission behavior.

The `rust-finalization` case additionally crosses the real Rust adapter/native
C ABI. It rejects completion after cleanup retires readiness, accepts normal
successful cleanup and preserves conservative interruption cursors. Missing final
counts, stalled output, malformed evidence and noncontiguous framing are rejected
by the same production Rust policy. Converted-input fixtures also check exact
partial release, repeated PTT and fresh-operation recovery through that ABI.
Essential cases live in `ios_media.rs` and `DeviceMedia.swift`; the ignored wrapper below
only includes those source owners. It adds no production FFI, build flag or
dependency. First build the iOS Rust test dependencies with the command above,
then compile/link the existing harness (from repository root):

```bash
KIKI_FINALIZATION_PROOF="${CARGO_TARGET_DIR:-$PWD/target}/ios-finalization-proof"
python3 - <<'PY'
import json, os, subprocess
from pathlib import Path
root = Path.cwd()
target = Path(os.environ.get("CARGO_TARGET_DIR", "target")).resolve()
proof = target / "ios-finalization-proof"
proof.mkdir(exist_ok=True)
wrapper = proof / "wrapper.rs"
wrapper.write_text("".join(
    f"#[path = {json.dumps(str(root / 'crates/kiki-desktop/src' / file), ensure_ascii=False)}] mod {module};\n"
    for file, module in [("error.rs", "error"), ("media_policy.rs", "media_policy"), ("ios_media.rs", "native_media")]
))
deps = target / "aarch64-apple-ios-sim/debug/deps"
args = ["rustc", "--edition=2021", "--crate-type=staticlib",
        "--target", "aarch64-apple-ios-sim", "--cfg", "test",
        "--crate-name", "kiki_media_finalization_proof", str(wrapper),
        "-L", f"dependency={deps}", "-L", f"dependency={target / 'debug/deps'}"]
for crate in ["serde", "serde_json", "thiserror", "ts_rs"]:
    artifact = max(deps.glob(f"lib{crate}-*.rlib"), key=lambda p: p.stat().st_mtime)
    args += ["--extern", f"{crate}={artifact}"]
subprocess.run(args + ["-o", str(proof / "libkiki_media_finalization_proof.a")], check=True)
PY
xcrun --sdk iphonesimulator swiftc -D KIKI_MEDIA_TESTS \
  -D KIKI_RUST_FINALIZATION_TESTS -target arm64-apple-ios26.0-simulator \
  -sdk "$(xcrun --sdk iphonesimulator --show-sdk-path)" \
  crates/kiki-desktop/ios/{DeviceMedia,ProtectedRio,MediaTests}.swift \
  "$KIKI_FINALIZATION_PROOF/libkiki_media_finalization_proof.a" \
  -o "$KIKI_FINALIZATION_PROOF/finalization-tests"
xcrun simctl spawn booted "$KIKI_FINALIZATION_PROOF/finalization-tests" rust-finalization
```

This is synthetic completion evidence, not actual DSP/acoustic playback. The
standalone include may warn about unused unrelated adapter surfaces; normal
Cargo/Clippy checks remain separate. No default media/capability cases are needed.

The optional `voice-processing`, `voice-processing-active` and
`native-vp-admission` capability cases require a microphone-declared Simulator
bundle with granted permission; do not classify bare executable permission
failure as DSP failure. The active probe counts callback metadata only. The
remote guide records the tested runtime limits. The [frontend tests](../../../desktop/src/__tests__)
own UI regression coverage.

The native [XCUITest source](../ios/UITests/ClientIdleUITests.swift) drives the
separately installed app through public accessibility. The standalone
`KikiClientUITests` scheme owns only its runner; it does not rebuild or inject
state into Kiki. Select a named test explicitly and supply endpoint/signing/device
configuration outside source. The [remote guide](../../../docs/ipc/remote-client.md#native-xcuitest-driver)
owns build/run commands, exact Simulator versus physical allocation, PTT stimulus
markers and the remaining physical evidence gate. App and runner provenance must
be recorded separately. No public XCTest lock button is available; lock/unlock
requires operator coordination.

### Settings and client workflows

- [Environment commands](env_config.rs) require `set_env_value(key, value, expected_revision)`.
  Read a fresh revision after a conflict. Secret values are absent from both
  single and bulk reads. The configuration owner exposes credential status.
- [Rio Training](../../../docs/specs/radio-training.md) owns the exercise conversation.
  The voice worker reports playback. Simulated TX4 uses the direct voice
  path when enabled. Other simulated slots follow local PTT routing.
- The [Markdown reader](client_markdown_source.rs) freezes a committed page
  for a [private task](client_private_task.rs).
- [VR diagnostics](../../../docs/arch/vr-system.md#6-health-diagnostics)
  distinguish publication age from consumer liveness, which protocol v4
  reports as unknown.

### Window Management
- `show_window()` — Restore and focus
- `hide_window()` — Hide and retire the temporary settings view, preserving runtime.
  **Go Fly** awaits confirmation that the main window is hidden. If scheduling
  fails or the hide cannot be confirmed, Launch Readiness shows the error and
  lets the pilot retry when the required checks pass.

Windows Integration exposes Show/Hide/Quit through both its native window menu
and tray, using one menu-event handler. Tray creation failure shows the existing
window with its independent menu. Secure duplicate launch restores that window
when hidden; it does not allocate another runtime. Incomplete or failed shutdown
also reveals the existing window while the lifecycle owner retains cleanup.

The [Windows Integration menu](integration_rio.rs) owns pending actions,
closing state, and confirmation dialogs. It delegates Start and roster-bound
Stop to the [host-local Rio service module](local_rio_service/mod.rs), which
checks the closing state while creating the launcher process. Protected
[attach and reconnect](integration_protected_rio.rs) use the authenticated
transport directly.

The [lifecycle CLI](../../../docs/tools/integration-lifecycle-cli.md) delivers
explicit commands over authenticated local administration. Its command-only
attachment creates no settings subscription. Waiting retains the verified pipe
peer process and protected retirement-event handles before Quit. The existing
cleanup owner alone publishes that event after its successful conjunction; waiting
success requires known acknowledgement, signal and exact-process zero exit within
one absolute deadline. Phase observations and `exit_ready` coordinate status and
exit requests; they are not additional cleanup proofs. Native nonzero return and
setup failure remain errors. Administration teardown can
make Status unavailable while the native window retains cleanup failure details.
See [Windows desktop roles](../../../docs/getting-started.md#windows-desktop-roles)
for launch and recovery instructions.

Windows child-driver tests inject an administration-retirement fixture into the
same Quit continuation, after real administration retirement. They verify that a
hidden window reveals incomplete or failed status, repeated Quit retains one
continuation and its resource, and confirmed completion permits normal exit.
The same family posts session-end only to its owned child window while retirement
is incomplete, verifying that framework zero exit without the signal fails the
production waiting command path.
Terminal injected failure ends through explicit test containment, not successful
product Quit. A separate tray-construction fault checks the actual fallback menu
and visible window. These test-only scenarios do not qualify real device cleanup
or replace runtime late-acquisition tests and native lifecycle observations.

Native test children configure private WebView profiles through the Tauri API
and do not open a CDP port. This preserves isolation on elevated Windows hosts,
where WebView2 can ignore environment overrides. Production configuration is unchanged.
The parent separately bounds native startup and the lifecycle scenario; the latter
starts at the driver's ready signal so cold WebView startup cannot consume the
required incomplete-shutdown observation. Both waits remain bounded.

## Dependencies

[Cargo.toml](../Cargo.toml) owns platform dependencies and feature selection.
See [desktop assembly](desktop_app.rs) for lifecycle wiring and the
[shared contracts](../../kiki-desktop-contracts/src/) for native payloads.

## Current Ownership Boundary

**Desktop shell owns**: Tauri bootstrap, tray/window behavior, `AppState`
registration, desktop-only command handlers, preview-process lifecycle, and
translation between runtime events and frontend events.

**Desktop adapter layer**: `wiring.rs`, `ux_events.rs`, `overlay_bridge.rs`,
`env_config.rs`, and the small re-export modules bind reusable services to
Tauri APIs. They are integration seams, not the primary home of business logic.

**Reusable crates own**: runtime construction, speech recognition and dispatch,
world-model state, shared contracts/configuration, VR runtime behavior, and
DCS/tooling logic.

## Architecture Highlights

**Desktop shell design**: this crate owns lifecycle management, tray/window
behavior, and frontend command/event bridging, while reusable business logic
lives in `kiki-runtime`, `kiki-speech`, `kiki-api`, `kiki-vr`, and related
support crates.

**Runtime attachment**: [desktop app assembly](desktop_app.rs) selects composition before local network
preflight. Only `local_runtime` constructs `kiki_runtime::wiring::RuntimeWiring`
inside Tauri setup; `wiring.rs` attaches Tauri-specific pieces such as the
event bus, UX sink, heartbeat, captured-binding forwarding, and app state.

**Desktop-local commands**: this crate adds Tauri-only wrappers where the UI
needs frontend-specific behavior, such as voice-sample playback, environment
editing, preview-process management, and event emission.

**VR overlay isolation**: `kiki-vr` still runs the VR overlay on a dedicated
thread behind a `VrOverlayHandle`; this crate only forwards commands and health
queries through Tauri.

## Native test diagnostics

The [Windows native startup tests](desktop_app/tests.rs) relaunch the shared
`kiki-desktop` test harness with private child-output files.
Failures report the last 16 KiB,
elapsed time, native startup stages and lifecycle readiness. Output collection
does not wait for inherited pipe EOF. The parent retains finite startup/scenario
deadlines and terminates/reaps its owned child on timeout or early return;
stage receipts describe progress and never replace readiness or custody assertions.

The [Windows role check](../../../scripts/check-desktop-binary-roles.ps1)
launches the three product executables from the package-only build. From the
repository root, run the same check with PowerShell 7:

```powershell
cargo build --locked -p kiki-desktop --bins --target-dir target/shared
if ($LASTEXITCODE -ne 0) { throw 'Desktop build failed' }
./scripts/check-desktop-binary-roles.ps1 -BinaryDirectory target/shared/debug
```

When a setup or lifecycle child reaches its startup deadline, the parent
logs the fixture process tree before termination and checks the observed
process identities again after reaping the child. Browser records include
the executable version and whether its command line references the fixture
profile, when Windows exposes that metadata. Compare process IDs and
creation timestamps to identify a descendant that survived cleanup.

If the x64 Windows SDK Console Debugger (CDB) is installed in its default
location, the parent also attempts a text stack capture of the thread that
logged the WebView build call. The process snapshots
and stack capture have separate time limits. Unavailable diagnostics are
reported alongside the original timeout.
The negative retirement-receipt check scans the complete output with bounded
memory; truncating the displayed tail does not narrow that assertion.

### Bundled Rio management isolation on Windows

From a Windows checkout with Go on PATH and the desktop icons materialized
through Git LFS, compile the Integration test harness and then run it directly
from a shell that permits detached processes. Cargo's test job can prevent Rio
from launching its detached child.

```powershell
$build = cargo test --locked -p kiki-desktop --bin kiki-desktop --no-default-features --no-run --message-format=json
if ($LASTEXITCODE -ne 0) { throw 'Integration test harness build failed' }
$harness = @($build | ConvertFrom-Json | Where-Object {
    $_.reason -eq 'compiler-artifact' -and $_.target.name -eq 'kiki-desktop' -and $_.profile.test -and $_.executable
} | Select-Object -ExpandProperty executable)
if ($harness.Count -ne 1) { throw 'Expected one Integration test harness' }
& $harness[0] --ignored --nocapture --exact local_rio_service::tests::isolation::bundled_windows_rio_management_isolation
if ($LASTEXITCODE -ne 0) { throw 'Bundled Rio management isolation test failed' }
```

The test builds the installer sidecar's Go entry point with
`CGO_ENABLED=0` and the private `kiki_windows_rio_verification` build tag. It
places each fixture's sidecar beside its own copy of the Integration test
executable in a separate temporary directory and starts two deterministic,
unpaired instances on OS-assigned loopback ports.

Each fixture passes a fresh 32-character lowercase hexadecimal
`KIKI_RIO_TEST_MANAGEMENT_NAMESPACE` to Integration and the CLI. The Windows
verification builds require this selector and use a verification-only prefix
for the per-SID pipe, startup reservation, and service lease names. Standard
Windows binaries use the account-scoped names and reject the fixture selector. The test prints both
instances' identities, checks that B keeps its identity after malformed
management requests and after stopping A, and attempts both private Stop
operations during cleanup even if a check fails. If Start fails after spawning
a detached child, the verification launcher terminates and joins that child.
The test also holds a child before pipe publication until Integration times
out. It then terminates any surviving process using the fixture's own staged
executable path and waits for it to exit. Temporary directories are removed
when the test exits.

## Related Documentation

- [Voice v4 PTT delivery](../../kiki-runtime/src/ptt/event_loop/direct.rs) (live input and buffered radio fallback)
- [`kiki-runtime/src/ptt/`](../../kiki-runtime/src/ptt/) (PTT implementation)
- [desktop-settings-and-toolchain.md](desktop-settings-and-toolchain.md)
- [Speech Pipeline](../../kiki-speech/README.md)
- [Architecture Overview](../../../docs/arch/overview.md)
