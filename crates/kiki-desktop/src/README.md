# UI Desktop Module

## Purpose

Tauri GUI entry points and platform integration layer. On desktop this crate is the
Tauri shell around `kiki-runtime`, `kiki-speech`, and `kiki-vr`: it owns app
bootstrap, tray/window lifecycle, Tauri commands, and frontend event wiring,
while the reusable runtime services live outside this crate. The iOS library entry
provides only the remote Rio client; it excludes those desktop runtime services.

Responsibilities:
- Tauri window and system tray lifecycle
- Tauri IPC surface over runtime audio, PTT, process, status, and test-recognition services
- desktop-only configuration and environment editing commands
- preview and VR command forwarding on Windows
- Tauri event-bus / UX event bridging
- early deployment composition and private Rio client attachment, device media and presentation

## Public API

All `#[tauri::command]` functions are exported to the frontend via IPC:

### Deployment and Rio client presentation
Deployment commands expose the running composition, configuration errors and
restart state; client commands exchange bounded requests with the Rust socket
worker and return its observed snapshot or a typed error. See
[bootstrap.rs](bootstrap.rs) and [client.rs](client.rs) for their source-owned
command declarations.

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
same worker-facing media operations using the synchronous C ABI compiled from
[DeviceMedia.swift](../ios/DeviceMedia.swift). Swift owns engines, converters,
observers, native memory and bounded PCM/range queues; Rust never lends a pointer
beyond a synchronous call. JavaScript receives snapshots, never microphone PCM.

Capture keeps one converter through release and checks callback format, sample
time continuity, capture epoch and capacity before admitting samples. Stop
capture fences its epoch separately from output completion generations. Playback
advances only a contiguous prefix of `dataPlayedBack` completions. Native route,
interruption, foreground and engine loss silence media before signaling urgent
worker retirement. Permission callbacks can update preparation only; no callback
can Start or restore a retired operation. Connect/Recover replaces resources and
attachment explicitly; only the validated endpoint is persisted.

Admitted iOS media shares one lazy Voice Processing engine. Connect starts no
engine and installs no input tap. Native input mute must be verified before
player/tap use; output-only use remains muted/tap-free, and acknowledged PTT alone
opens ingress. Release mutes before removing the tap, without stopping pending
output; cancellation does not stop admitted input. After first admitted media,
the muted, tap-free idle graph stays warm until End or retirement. Native mute is
not hardware-off. The remote guide records actual DSP capability failures separately from synthetic native-owner lifecycle coverage.

[Passive audio observation](audio_status.rs) owns the local `AudioStatusSnapshot`
DTO, `get_audio_status` command and `audio-status-changed` event. Swift observes
system metadata and current owned-graph flags without creating/starting media;
the [panel](../../../desktop/src/components/AudioStatusPanel.tsx) subscribes before
its initial read and discards stale work. Non-iOS builds report unsupported.
The [remote guide](../../../docs/ipc/remote-client.md#passive-audio-status) owns
field caveats, observation lifecycle and qualification limits.

Metadata-only native proof can run the existing compiled harness with the
`audio-status` argument for scalar/fact checks, or `audio-status-observer` for
the production observer's asynchronous orchestration. `audio-status-commit` and
`audio-status-commit-encoded` inject invalidation during system reads and after
encoding to check the final publication fence and callback reentry.
`audio-status-retirement` holds the actual retirement producer at the foreign-stop
boundary; `audio-status-retirement-gap` holds it after owner unlock but before
the observer signal. Both check captured-generation rejection and one cleanup.
The orchestration modes substitute only SDK scheduling/registration and read-only
system metadata, and capture actual serialized publications. It covers blocked ingress bursts, owner/lifetime fences,
one reusable timer, late deadlines/completions and source cleanup. All metadata modes
construct no engine, start no session and perform no input/output. While voice
testing is prohibited, do not run the default media, shared-graph or native capability cases merely to check this panel.

The [remote guide](../../../docs/ipc/remote-client.md#ios-build-install-and-run)
owns build/install/run and recorded qualification. Focused tests, from repo root:

```bash
# Same production codec/worker on macOS; fixtures replace device/provider stimuli.
cargo test -p kiki-desktop --bin kiki-desktop --no-default-features
npm --prefix rio run test:offline-remote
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
  crates/kiki-desktop/ios/DeviceMedia.swift crates/kiki-desktop/ios/MediaTests.swift \
  -o target/kiki-ios-media-tests
xcrun simctl spawn booted "$PWD/target/kiki-ios-media-tests"
xcrun simctl spawn booted "$PWD/target/kiki-ios-media-tests" ingress-gates
xcrun simctl spawn booted "$PWD/target/kiki-ios-media-tests" shared-graph
for scenario in positive gap overlap timestamp rate frames format capacity late; do
  xcrun simctl spawn booted "$PWD/target/kiki-ios-media-tests" "$scenario"
done
```

The native harness covers converter continuity/tail, sample/range bounds,
contiguous completion, stalled-output deadlines, setup/retirement races, invalid
capture evidence and late callbacks. The production notification consumer is also
checked with deterministic route facts for the single initial category-change
exception, exact route/configuration/format matching, pending preparation and
closure before media use or retirement. It does not establish actual microphone
permission handling or certify output acoustics. Shared-graph owner tests use a
compile-time-only synthetic IO double and are explicitly not native DSP evidence.
The no-IO `activation-preparation` mode exercises the actual preparation arming,
commit and notification consumer for initial category setup and activation-only
Recover. It verifies one attempt/event per owner, pending/delayed exact facts,
failure/stale/media/End fences and fresh-owner readiness without session activation.
The metadata-only `vp-setup-notifications`, `vp-revoked-start` and
`vp-end-during-setup` modes exercise actual owner setup/notification/End
orchestration with a synthetic starter and stopped graph. They perform no native
IO, tap or PCM retention: they prove bounded setup admission/fencing, not DSP or
physical capability. The setup scope accepts one setter-scoped route8 with exact
settled facts: only raw input channels may change on the same physical input,
while output/configuration/rate and processed formats stay guarded. It closes
before engine start; all other notifications retain retirement. The remote guide owns the Device Hub microphone constraint
and remaining physical comparison.
`warm-operation-graph`, `warm-output-graph` and `shared-graph` exercise repeated
admission/release, muted/tap-free operation gaps, output cursors/cancellation and
End/fault cleanup with the explicit synthetic IO double. Its running/player
state replaces SDK prepare/start/play; these modes emit no audio and collect no
hardware input. The single graph lives until End/retirement after first admitted
media; it never starts at Connect/Ready. The remote guide cites NC-05/NC-07 for
local End stop and explicit fresh-authority recovery after native teardown.
The `rust-finalization` case additionally crosses the real Rust adapter/native
C ABI. It rejects completion after cleanup retires readiness, accepts normal
successful cleanup and preserves conservative interruption cursors. Essential
cases live in `ios_media.rs` and `DeviceMedia.swift`; the ignored wrapper below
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
    for file, module in [("error.rs", "error"), ("ios_media.rs", "native_media")]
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
  crates/kiki-desktop/ios/DeviceMedia.swift crates/kiki-desktop/ios/MediaTests.swift \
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
remote guide records the tested runtime limits and fail-closed result. Frontend tests under `desktop/` cover
explicit endpoint recovery, control availability and pointer-held PTT release.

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
- `simulate_ptt(channel: PttTxSlot, pressed: bool)` — Test PTT (dev)
- `run_ptt_smoke(channel: PttTxSlot, hold_ms: Option<u64>)` → `PttSmokeResult` — Automated PTT press/release cycle for testing
- `get_available_aircraft()` → `Vec<AircraftSummary>` — Aircraft definitions that carry per-aircraft PTT slots
- `get_aircraft_tx_slots(aircraft_id: String)` → `Vec<AircraftTxSlotDef>` — TX slot definitions for one aircraft
- `get_aircraft_ptt_bindings(aircraft_id: String)` → `HashMap<PttTxSlot, PttBinding>` — Persisted per-aircraft bindings

### Process Management
- `start_rio()` — Launch Rio subprocess
- `stop_rio()` — Terminate Rio
- `restart_rio()` — Restart Rio
- `get_process_status()` → `Vec<ProcessStatus>`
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
- `start_core()` — N/A (core auto-starts in setup)
- `stop_core()` — Signal core shutdown
- `get_core_health()` → JSON health status
- `get_core_state()` → Unified world model snapshot
- `get_connectivity()` -> `ConnectivityChangedPayload` — Current connectivity snapshot
- `get_comms()` -> `CommsChangedPayload` — Current comms snapshot; returns an empty same-shaped payload when comms have not been populated
- `get_flight_context()` -> `FlightContextChangedPayload` — Current flight context snapshot
- `get_app_mode()` → "dev" | "installed" | "custom"

### Settings & Config
- `get_settings()` / `save_settings()` — JSON persistence
- `get_env_value(key)` / `set_env_value(key, value)` — Environment variable access
- `get_all_env_values()` → Map of env vars
- `get_all_config_keys()` → Array of config key names

### Window Management
- `show_window()` — Restore and focus
- `hide_window()` — Hide to tray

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
- **`bootstrap.rs`** — strict `desktop-client.json` reader and restart-based mode persistence before local runtime construction.
- **`client.rs`** — existing snapshot shape, Tauri commands and deployment command allowlist.
- **`client_transport.rs`** — private attachment worker: endpoint trust, hello, command deadlines, bounded writer, media admission, lifecycle and outcome projection.
- **`native_media.rs`** — CPAL device owner for admitted capture and conservatively measured playback.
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
- **`wiring.rs`** — `wire_tauri()` adapter that attaches `kiki_runtime::wiring::RuntimeWiring` to Tauri.
- **`ux_events.rs`** — Tauri implementation of the runtime UX event sink.
- **`overlay_bridge.rs`** — helper for emitting overlay-trigger events to the frontend.
- **`events.rs`** — ts-rs-derived wire-format payloads for the three domain-scoped Tauri events (`connectivity-changed`, `comms-changed`, `flight-context-changed`) emitted from `wiring.rs` and returned by the matching hydration commands. ts-rs derives are confined to this crate per [ADR-020](../../../docs/adr/contract-source-of-truth.md).
- **`env_config.rs`** — Tauri environment/config editing layer backed by `kiki_core::config_registry`.
- **`platform.rs`** — Linux/WSL and tray-behavior helpers.
- **`main.rs`** — Tauri app bootstrap, tray setup, app state registration, and command wiring.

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

**Runtime attachment**: `main.rs` selects composition before local network
preflight. Only `local_runtime` constructs `kiki_runtime::wiring::RuntimeWiring`
inside Tauri setup; `wiring.rs` attaches Tauri-specific pieces such as the
event bus, UX sink, heartbeat, captured-binding forwarding, and app state.

**Desktop-local commands**: this crate adds Tauri-only wrappers where the UI
needs frontend-specific behavior, such as voice-sample playback, environment
editing, preview-process management, and event emission.

**VR overlay isolation**: `kiki-vr` still runs the VR overlay on a dedicated
thread behind a `VrOverlayHandle`; this crate only forwards commands and health
queries through Tauri.

## Related Documentation

- [`kiki-runtime/src/bridge/`](../../kiki-runtime/src/bridge/) (bridge implementation)
- [`kiki-runtime/src/ptt/`](../../kiki-runtime/src/ptt/) (PTT implementation)
- [desktop-settings-and-toolchain.md](desktop-settings-and-toolchain.md)
- [Speech Pipeline](../../kiki-speech/README.md)
- [Architecture Overview](../../../docs/arch/overview.md)
