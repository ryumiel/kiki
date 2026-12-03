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

## Public API

All `#[tauri::command]` functions are exported to the frontend via IPC:

### Deployment and Rio client presentation

The approved [application behavior](../../../docs/specs/application-roles-and-lifecycle.md)
and [state handoff](../../../docs/ipc/integration-admin.md) define the intended
Frontend/Integration transition. `client.rs` carries native state identity,
subscription, envelope and invalidation DTOs with generated ts-rs mirrors. These
do not yet replace the existing getter/commands or implement a native event
publisher. Existing deployment composition remains current below.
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
The [socket worker](client_transport.rs) selects private Unix or explicit TCP
through [client_endpoint.rs](client_endpoint.rs); the
[remote guide](../../../docs/ipc/remote-client.md) owns configuration, trust and
separate qualification. Both use the same bounded worker, codec and device owner.
The worker grants initial Start after matching
handshake and acknowledged device readiness, independently of Core and before
provider operation readiness. Start and reattachment do not capture audio.

Provider failure/retirement guidance points to Rio configuration, credentials
and connectivity; media failures point to microphone permission and devices.
Ordinary provider status cannot hide revoked local media readiness. Operation
loss stops owned media, and restored connectivity requires explicit fresh Start.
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

For [protected iPhone v3](../../../docs/ipc/remote-client.md#iphone-v3-on-a-paired-rio-host),
the [iOS profile](ios_rio_profile.rs) owns staged and active pairing state. Its
[native bridge](../ios/ProtectedRio.swift) receives the one-time code and keeps
credentials in the non-synchronizing, device-bound Keychain. An app-container
installation ID scopes the distinct credential and routing identity items.
A fresh installation creates its own ID and an app update reuses the existing
ID. On desktop, [device identity](device_identity.rs) shares the routing ID
under the OS account's non-roaming application data while
[pairing profiles](desktop_rio_profile.rs) keep the credentials per installation.
The [connector](protected_rio.rs)
hands the same authenticated TLS stream to the common v3 worker. The WebView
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

### Audio Management
- `start_audio_capture(device_name: Option<String>)` — Begin microphone input
- `stop_audio_capture()` — Stop capture
- `get_audio_capture_status()` → `AudioCaptureStatus`
- `get_audio_input_level()` → f32 (RMS dB)
- `set_output_device(device_name: String)` — Switch playback device
- `set_lane_volume(lane: String, volume: f32)` — Control agent/sfx/system volume
- `play_voice_sample(voice_id: String)` — Play .opus voice file

### Device Enumeration
- `get_input_devices()` → `Vec<AudioDevice>` — List audio input devices
- `get_output_devices()` → `Vec<AudioDevice>` — List audio output devices

### PTT (Push-to-Talk)
- `get_ptt_state()` → `PttState` (bindings + active channel)
- `get_ptt_slot_info()` → `Vec<PttSlotInfo>` — Radio name, frequency, recipients per slot
- `set_ptt_binding(channel: PttTxSlot, binding: Option<PttBinding>)` — Map joystick button
- `start_ptt_listening(channel: PttTxSlot)` — Begin button capture
- `stop_ptt_listening()` — End capture
- `poll_captured_binding()` → `Option<CapturedBinding>` — Get captured button
- `simulate_ptt(channel: PttTxSlot, pressed: bool)` — Test PTT. For Integration
  with direct Rio input enabled, simulated TX4 uses the direct voice path without
  a controller binding. Other simulated slots use the local PTT event path.
- `run_ptt_smoke(channel: PttTxSlot, hold_ms: Option<u64>)` → `PttSmokeResult` — Automated PTT press/release cycle for testing
- `get_available_aircraft()` → `Vec<AircraftSummary>` — Aircraft definitions that carry per-aircraft PTT slots
- `get_aircraft_tx_slots(aircraft_id: String)` → `Vec<AircraftTxSlotDef>` — TX slot definitions for one aircraft
- `get_aircraft_ptt_bindings(aircraft_id: String)` → `HashMap<PttTxSlot, PttBinding>` — Persisted per-aircraft bindings

### Process Management
- `start_rio()` — Launch Rio subprocess
- `stop_rio()` — Terminate Rio
- `restart_rio()` — Restart Rio
- `get_process_status()` → `Vec<ProcessStatus>`
- `get_rio_preferences()` reads the Windows Integration profile's Rio provider and OpenAI auth file path.
- `apply_rio_preferences(preferences, restart_if_running?)` saves the selection and returns the resulting preferences. A provider change or a path change while OpenAI is active restarts only Rio. After a confirmed Grok settings change the optional flag requests the same single restart for a live Grok child. It defaults to false. The process status includes readiness for the supervised launch.
- `detect_dcs_paths()` → `DcsPathsResult` (registry scan)

### VR & Preview (Windows)
- `update_vr_preview(settings: VrSettings)` — Send overlay config
- `launch_preview()` — Start vr-compositor preview
- `stop_preview()` — Terminate preview
- `list_vr_profiles()` → `Vec<ProfileInfo>` — Available VR overlay profiles
- `get_active_vr_profile(settings: VrSettings)` → `ActiveProfile` — Profile that best matches the given settings
- `apply_vr_profile(profile_id: ProfileId, settings: VrSettings)` → `VrSettings` — Settings with the profile applied; the caller persists them
- `get_vr_health()` → `VrHealthStatus` — Expiring worker observations plus historical payload and
  publication ages; protocol v4 reports consumer liveness as unknown. See [health
  diagnostics](../../../docs/arch/vr-system.md#6-health-diagnostics).

### Core Runtime
- `start_core()` requests a fresh Integration runtime after confirmed flight retirement.
- `stop_core()` — Fence and retire the embedded runtime
- `get_core_health()` → JSON health status
- `get_core_state()` → Unified world model snapshot
- `get_connectivity()` -> `ConnectivityChangedPayload` — Current connectivity snapshot
- `get_comms()` -> `CommsChangedPayload` — Current comms snapshot; returns an empty same-shaped payload when comms have not been populated
- `get_flight_context()` -> `FlightContextChangedPayload` — Current flight context snapshot
- `get_app_mode()` → "dev" | "installed" | "custom"

### Settings & Config
- `configuration_read/update` and credential commands — revision-checked runtime-owner adapter; `get_settings()` remains a read-only compatibility getter
- `get_env_value(key)` / `set_env_value(key, value)` — Environment variable access
- `get_all_env_values()` → Map of env vars
- `get_all_config_keys()` → Array of config key names

### Window Management
- `show_window()` — Restore and focus
- `hide_window()` — Hide and retire the temporary settings view, preserving runtime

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

### Intent Testing
- `list_recipient_classes()` → `Vec<RecipientClass>` — All loaded recipient classes
- `list_intents_for_class(class: RecipientClass)` → `Vec<IntentEntry>` — Intents for a class
- `start_test_recognition(class: RecipientClass)` — Start test recognition session
- `stop_test_recognition()` → `TestRecognitionResult` — Stop and get matched intent
- `list_wav_fixtures(class: RecipientClass)` → `Vec<WavFixture>` — Available WAV test files
- `test_recognition_with_wav(class: RecipientClass, fixture_name: String)` → `TestRecognitionResult` — Test recognition with a WAV file
- `list_capabilities(class: Option<RecipientClass>)` → `Vec<CallabilityEntry>` — Intent callability against the current world model

### Session Events
- `get_session_events(filter: Option<String>, search: Option<String>, offset: u32, limit: u32, session_id: Option<String>)` → `Vec<SessionEventDto>` — Historical event query over the startup-captured session directory shared with `EventLogger` (limit capped at 500). At startup, `EventLogger` creates the captured session directory and its missing ancestors before opening its JSONL file; queries remain read-only. Unavailable or unreadable storage returns the command's existing read error, while accessible empty history returns an empty list. Live timeline events remain separate.

### Diagnostics
- `log_frontend_error(message: String, source: Option<String>, component_stack: Option<String>)` — Record a frontend error in the desktop log

## Sub-Modules

- **`audio.rs`** — re-export shim for `kiki_runtime::audio` plus Tauri device-enumeration commands and local voice-sample playback wrapper.
- **`bootstrap.rs`** selects fixed product role and presentation from the Cargo target.
- **`bootstrap_file.rs`** — private std-only filesystem read decision used by bootstrap: only a confirmed missing path returns absence; dangling links, unreadable paths and invalid UTF-8 remain errors. The standalone [source test root](../../../scripts/bootstrap-file-tests.rs) tests this production module without Tauri. Its Linux coverage stops at that read decision; it does not execute `BootstrapState` parsing, projection or persistence. The existing full bootstrap tests remain in `bootstrap.rs` for desktop test runs.
- **`client.rs`** — existing snapshot shape, Tauri commands and deployment command allowlist.
- **`client_transport.rs`** — private attachment worker: endpoint trust, hello, command deadlines, bounded writer, media admission, lifecycle and outcome projection.
- **`media_policy.rs`** — shared Rust admission, framing, accounting and finalization policy for the platform media owners.
- **`native_media.rs`** — CPAL device owner for admitted capture and conservatively measured playback.
- **`ios_media.rs`** — Rust adapter for the synchronous Swift media boundary and qualified completion events.
- **`bridge.rs`** — re-export shim for `kiki_runtime::bridge::stream`.
- **`ptt.rs`** — re-export shim for `kiki_runtime::ptt`.
- **`supervisor.rs`** — re-export shim for `kiki_runtime::supervisor`.
- **`settings.rs`** — thin Tauri wrappers around `kiki_runtime::settings`.
- **`commands/`** — desktop command handlers grouped by domain:
  - `audio.rs` — audio capture/playback and lane-volume commands
  - `ptt.rs` — PTT state, bindings, slot info, simulation, smoke test
  - `status.rs` — embedded-core health/state, app mode, DCS path detection, and hydration snapshot commands
  - `process.rs` — window management and agent/core lifecycle commands
  - `vr.rs` — VR preview, profiles, and health commands
  - `test_recognition.rs` — recognition-fixture and intent-test commands
  - `session_events.rs` — session event surfaces for the frontend
  - `diagnostics.rs` — frontend error logging command
- **`wiring.rs`** — Adapts `DesktopApplication` to Tauri startup, commands, and events.
- **`ux_events.rs`** — Tauri implementation of the runtime UX event sink.
- **`overlay_bridge.rs`** — helper for emitting overlay-trigger events to the frontend.
- **`events.rs`** — ts-rs-derived wire-format payloads for the three domain-scoped Tauri events (`connectivity-changed`, `comms-changed`, `flight-context-changed`) emitted from `wiring.rs` and returned by the matching hydration commands. ts-rs derives are confined to this crate per [ADR-020](../../../docs/adr/contract-source-of-truth.md).
- **`env_config.rs`** — Tauri environment/config editing layer backed by `kiki_core::config_registry`.
- **`platform.rs`** — Linux/WSL and tray-behavior helpers.
- [Desktop entry points](main.rs) pass the compiled executable name to the
  shared [Tauri application](desktop_app.rs) for role selection, app assembly,
  and event routing. The [Frontend](frontend_lifecycle.rs) and
  [Integration](integration_lifecycle.rs) handlers own their resources through shutdown.

## Dependencies

- `tauri` (v2) — desktop app framework and IPC surface
- `kiki-runtime` — reusable runtime services and staged startup
- `kiki-speech` — speech actor and recognition types surfaced through desktop state
- `kiki-api` — unified state shaping used by desktop status commands
- `kiki-tools` — DCS installation detection utilities used by desktop status commands
- `kiki-vr` — VR overlay integration on Windows
- `kiki-core` — shared config, intent, contract, and path types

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

- [`kiki-runtime/src/bridge/`](../../kiki-runtime/src/bridge/) (bridge implementation)
- [`kiki-runtime/src/ptt/`](../../kiki-runtime/src/ptt/) (PTT implementation)
- [desktop-settings-and-toolchain.md](desktop-settings-and-toolchain.md)
- [Speech Pipeline](../../kiki-speech/README.md)
- [Architecture Overview](../../../docs/arch/overview.md)
