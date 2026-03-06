# Agent Instructions

## What this repo is
Naval Aviation Voice Companion for DCS World (F-14 Tomcat). It provides voice-controlled communication automation, real-time cockpit telemetry, and VR-friendly overlays. The system uses a **Library + wrappers architecture**: a unified Rust Core library (`kiki-core`) wrapped by a Tauri GUI (`kiki-desktop`) or a headless CLI. AI-driven voice orchestration is handled by the Node/TypeScript Agent Service via xAI Grok.

## Golden Path (end-to-end flow)
1. **DCS Telemetry**: DCS-BIOS exports cockpit state via UDP multicast (239.255.50.10:5010) to the CoreRuntime ([docs/arch/overview.md](docs/arch/overview.md)).
2. **Voice Input**: The Agent Service captures pilot voice via LiveKit and performs intent recognition using xAI Grok.
3. **IPC Request**: The Agent sends a `tool_request` JSON payload to the Core via WebSocket (canonical port `7200`) or via Tauri IPC if using the GUI.
4. **System Execution**: The Core executes the intent (e.g., seat reset, VAICOM command) and emits state updates.
5. **Overlay Feedback**: The Core broadcasts `overlay` updates to the desktop UI; on Windows kiki-desktop can also publish the latest overlay state to VR shared memory for the OpenXR layer.

## How to run
- Canonical setup/run/config/troubleshooting runbook: [docs/getting-started.md](docs/getting-started.md).
- Mode chooser:
  - **GUI + Core runtime:** [Running the System](docs/getting-started.md#running-the-system)
  - **Headless Core / CLI workflows:** [Running the System](docs/getting-started.md#running-the-system)
  - **Verification and smoke tests:** [Verification](docs/getting-started.md#verification)
- **Intent Testing Tab** (kiki-desktop-only): open the app and navigate to "Intent Testing" to browse recipient classes and test recognition with the live Vosk pipeline.
- **Intent Testing (Tauri Commands)**: Available via the Intent Testing tab in the kiki-desktop GUI:
  - `list_recipient_classes` — Returns a sorted list of all recipient classes with loaded intents.
  - `list_intents_for_class(class)` — Returns all intents for a given recipient class.
  - `start_test_recognition(class)` — Starts a test recognition session with the real Vosk pipeline for a recipient class.
  - `stop_test_recognition()` — Stops the test session and returns the matched intent (if any).
  - **Event**: `test-recognition-partial` — Emitted during test recognition with partial transcript text (approximately every 200ms).
- **Environment**: Set `CORE_BIND_ADDR=0.0.0.0` for WSL/Linux cross-network access if needed. See [App Data Directories](docs/getting-started.md#app-data-directories) for `KIKI_DATA_DIR` and `KIKI_DEV`.

## How to test
- **Core Tests**: `cargo test --workspace` (works on both Linux and Windows).
- **Vosk recognition tests**: `#[ignore]` by default (local-only). Run manually with vosk DLL in PATH: `set PATH=%PATH%;third_party\vosk-win64-0.3.45 && cargo test -p kiki-core -- --include-ignored`
- **Agent Tests**: `npm test` in `rio/`.
- **IPC Smoke Test**: `powershell scripts/run-ipc-smoke.ps1` (Windows only).
- **Contract Validation**: `npm run validate:contracts` in `rio/` to ensure JSON schemas match implementation.

## Where to find things (repo map)
- `crates/kiki-core/src/`: Domain logic, context management, and rule evaluation.
  - `session_log.rs`: Append-only JSONL session event persistence (`SessionLog`). One file per session under `data/sessions/`. Defines `SessionEvent` and `SessionEventKind`.
  - `logging.rs`: `EventLogger` wrapping optional `SessionLog` for structured event recording.
  - `speech/`: Local Vosk-based speech recognition and fallback orchestration. Production PTT uses `speech/actor.rs` (`SpeechHandle.press/release`) with dynamic structured grammar via `speech/radio_session.rs`. `speech/ptt_dispatcher.rs` provides `PttDispatcher::dispatch()` — the high-level dispatch orchestrator that accepts `RecognitionResult` + `RadioContext` and routes through the tool bridge. `speech/dispatch.rs` provides the low-level `dispatch_tool_request()` for ToolRequest construction and the `IntentExecutor` trait that decouples the pipeline from the concrete `CoreRuntime`. `speech/session_state.rs` contains session lifecycle types extracted from the orchestrator. `speech/structured_payload.rs` provides `build_dispatch_payload()` for constructing dispatch payloads from recognition results. `speech/mod.rs` exports `create_default_backend()` factory, `resolve_model_path()` helper, `BackendHealthStatus` enum, and shared types (`PttPressOutcome`, `RecipientClass`). `speech/vosk_preflight.rs` provides pre-flight filesystem validation for the Vosk model directory. Health checks flow through the actor chain: `SpeechHandle.health_check()` → `RecognitionOrchestrator` → `RecognizerBackend`.
    - `intents/`: Dynamic intent catalog and definition management.
- `intent_definitions/`: JSON intent definition files. Files prefixed with `_` (e.g. `_grammar_tokens.json`, `_recipient_map.json`) are metadata files loaded by specific subsystems, not the IntentCatalog scanner.
- `crates/kiki-api/src/`: HTTP and WebSocket servers for IPC.
- `crates/kiki-dcs/src/`: External integrations (DCS-BIOS, VAICOM, DCS-Lua).
- `crates/kiki-tools/src/cli/`: Headless CLI entry point.
- `crates/kiki-desktop/src/`: Tauri GUI shell — desktop integration (Audio, PTT, VR wiring). PTT session lifecycle delegates to `crates/kiki-core/src/speech/actor` (`SpeechHandle`) with core-owned dynamic radio grammar session setup. Intent dispatch delegates to `crates/kiki-core/src/speech/ptt_dispatcher::PttDispatcher` (no business logic in UI layer). Audio capture is decoupled from the Agent Service WebSocket — `BridgeClient.start_capture()` feeds audio to local Vosk recognition independently, while WS streaming is optional and connects in the background. All PTT TX slots (Radio, ICS, System+Agent) use Vosk-first recognition.
  - `commands/`: Tauri command handlers extracted by domain (audio, ptt, status, vr, process, test_recognition, session_events).
  - `audio/`: Audio subsystem (capture, codec, devices, mixer, sfx). SfxBank includes earcon assets (confirmed/blocked/warning).
  - `ptt/`: PTT subsystem (event_loop, handler, joystick, channel). Intent dispatch delegates to crates/kiki-core/src/speech/ptt_dispatcher::PttDispatcher (no business logic in UI layer).
  - `wiring.rs`: `RuntimeWiring` struct — Tauri-independent subsystem initialization (CoreRuntime, Speech, Audio, PTT, Bridge). `new(Handle)` is testable without Tauri; `wire_tauri()` handles AppHandle-dependent wiring. Includes push-event watchers: `watch_world_model` (revision-gated, 100ms + 30s reconciliation), `watch_process_status` (change-detected, 500ms), `watch_audio_health` (adaptive 10Hz/1Hz), `core-heartbeat` (10s interval, shutdown-aware via `tokio::select!`). PTT state changes are pushed via `broadcast` channels in `ptt/handler.rs`.
  - `ux_events.rs`: UX event payload types and fire-and-forget emission helpers for Tauri IPC. Payload structs mirror `contracts/ui-event-*.schema.json`.
- `rio/`: Node/TypeScript service for AI orchestration and voice.
- `desktop/`: Tauri frontend (React) and configuration.
  - `core/`: Typed SDK modules wrapping all Tauri `invoke()` calls — `coreApi.ts`, `audioApi.ts`, `pttApi.ts`, `processApi.ts`, `settingsApi.ts`, `testRecognitionApi.ts`, `vrApi.ts`. No raw `invoke()` outside this directory.
  - `stores/`: Zustand state stores replacing prop drilling. `worldStore.ts` (server-authoritative push state: coreState, processStatus, pttState, audioHealth; includes reconnection state with heartbeat watchdog and exponential backoff retry), `sessionStore.ts` (event streams: messages, agentStatus, uxEvents, pttSession; 1000-message ring buffer), `uiStore.ts` (local UI: activeTab, devices, devPttOverrides, settingsScrollTarget for deep-linking), `toastStore.ts` (toast notifications: severity-based durations, max 5 visible, ARIA-compliant, pending queue). All server state arrives via Tauri push events — zero polling.
  - `hooks/`: React hooks for Tauri event subscriptions — `useUxEvents.ts` (ux-event channel), `usePttSession.ts` (ptt-session channel), `useRecognitionPartials.ts` (recognition-partial channel), `useAutoSave.ts` (reusable auto-save with debounce, deep equality, toast feedback). Hooks are called at App.tsx level so subscriptions survive tab switches.
  - `lib/`: Shared utilities — `ringBuffer.ts` (immutable `pushToRing` for zustand store arrays), `retry.ts` (`withRetry` exponential backoff with jitter and AbortSignal support), `transcript-dedup.ts` (transcript deduplication).
  - `components/toast/`: Toast notification UI — `Toast.tsx` (individual toast with ARIA roles), `ToastContainer.tsx` (bottom-right stacked container with `aria-live`), `Toast.css` (severity-based color theming).
  - `types/ux-events.ts`: Discriminated union types for UX events matching `contracts/ui-event-*.schema.json`.
    - `components/views/`: Pilot-facing dashboard views — `LaunchReadinessView` (pre-flight checklist with deep-links and mic test), `SessionTimelineView` (live + historical event timeline with filters and search), `CallabilityView` (capability availability with cooldown timers and recipient class grouping), `VoiceHudView` (PTT + live transcript + recognition), `RadioPanelView` (radio grid + contact roster), `ActionFeedbackView` (tool dispatch correlation by traceId), `SystemHealthView` (process/audio/PTT polling).
    - `components/layout/Sidebar.tsx`: Three-section sidebar (Pre-Flight, In-Flight, Monitor & Debug). Monitor section auto-collapses after first health cycle. Keyboard shortcuts: Ctrl+H/T/K (semantic), Ctrl+1-9 (positional). Default tab: `launch-readiness`.
    - `components/intents/`: Intent Testing UI for browsing recipient classes and testing speech recognition end-to-end.
- `crates/kiki-runtime/`: Runtime services extracted from kiki-desktop — audio, PTT, bridge, settings, supervisor, wiring. Compiles without Tauri. Feature-gated: `audio-hardware` (cpal/opus), `gamepad` (gilrs). Contains `RuntimeWiring`, `RuntimeEventBus`, `UxEventSink` trait, `VrSettingsCompat`.
  - `src/audio/`: Audio capture, mixer, codec, SFX (feature-gated), null impls.
  - `src/ptt/`: PTT handler, joystick listener, event loop. `feedback_event.rs` defines `PttFeedbackEvent` — semantic PTT lifecycle events consumed by the earcon projector (audio feedback independent of visual overlay).
  - `src/bridge/`: WebSocket bridge client for Agent Service audio streaming.
  - `settings.rs`: Settings I/O, `VrSettingsCompat`, PTT binding restoration.
  - `wiring.rs`: `RuntimeWiring` — multi-stage subsystem initialization. Earcon/overlay split: VR overlay forwarding task (visual, `overlay_tx`) and PTT earcon projector task (audio, `feedback_tx`) are independent projections — `Subtitle` overlays produce no earcon; PTT audio flows through `feedback_tx` only.
  - `event_bus.rs`: `RuntimeEventBus` trait + `LoggingEventBus` (headless).
  - `headless.rs`: `NullUxEventSink` for headless mode.
  - `supervisor/`: Process management for rio and DCS integrations.
- `crates/kiki-headless/`: Headless binary — full flight assistant (core + audio + PTT + speech + VR) without desktop UI. Depends on `kiki-runtime` and `kiki-core`.
- `crates/kiki-tools/`: Rust utilities (VAICOM patcher, DCS backup tool, live testing). VAICOM types are re-exported from `kiki-core` — no local copies.
- `crates/kiki-vr/`: VR runtime wrapper (VrOverlayHandle, VrOverlay, VrBridge, VrSettings, VrProfiles). Includes DND flight-phase gating, widget animations, urgency-based opacity, profile presets, bidirectional health monitoring, earcon configuration, and accessibility settings.
- `crates/kiki-vr-compositor/`: Standalone VR overlay compositor (atlas + layout + shared memory + preview). Includes `WidgetRenderer` trait for open-closed widget extensibility, angular font sizing (`angular_sizing.rs`), and CPU-rasterized shape indicators for accessibility.
- `openxr-layer/`: OpenXR implicit API layer DLL (C++/CMake) — injects VR overlays into DCS World
- `contracts/`: Authoritative JSON schemas for IPC ([contracts/](contracts/)).
- `docs/arch/`: Architecture diagrams and design principles ([docs/arch/](docs/arch/)).
- `docs/ipc/`: WebSocket protocol and message definitions ([docs/ipc/](docs/ipc/)).
- `docs/specs/`: Intent specifications and grading rubrics ([docs/specs/](docs/specs/)).
- `docs/tools/`: CLI tool documentation (dcs-backup, vaicom-patcher).
- `desktop/e2e/`: Tauri end-to-end tests (Playwright).
- `rio/tests/e2e/`: Agent Service end-to-end tests.
- `.context/`: AI-assisted deep dives and technical context ([.context/](.context/)).

## Index
- [MAP.md](MAP.md): Full repository index and dependency map.
- [Architecture Overview](docs/arch/overview.md)
- [Getting Started Guide](docs/getting-started.md)
- [VAICOM Integration Docs](docs/vaicom/README.md)
- [Core-Agent IPC](docs/ipc/core-agent.md)
- [VR Overlay Shared Memory](docs/ipc/vr-overlay-shmem.md)
- [DCS Backup CLI](docs/tools/dcs-backup-cli.md)
- [Documentation Standard](DOCUMENTATION.md): AFDS v1 guidelines for repo documentation

---

## Conventions
- Prefer small, focused commits and scoped changes.
- Use Conventional Commits with a detailed description.
- Commit titles should be <= 70 chars; body lines <= 90 chars.
- Match existing formatting and style in each subproject.
- **Clippy**: Run `cargo clippy --workspace` before each commit. All warnings must be resolved or explicitly suppressed with `#[allow(clippy::…)]` and a justifying comment.
- Avoid adding unrelated dependencies.
- Update relevant documentation when making significant changes.
- **Documentation Process**:
  - Keep `docs/arch/overview.md` as the living system architecture document.
  - Create `docs/design/*.md` for each major feature before implementation.
  - Update `docs/roadmap/README.md` when phases are completed.
  - Archive completed planning docs to `docs/archive/`.
- **Docs are contract-first**: link to `contracts/` schemas; do not restate fields.
- **Relative Links**: All markdown links must be relative to the source file; do not add links that start with a leading slash.

## Documentation Validation

Documentation accuracy is enforced by automated validators:

- **Pre-commit hooks** (local): Validate doc file paths and port references before commit.
  - Setup: `git config core.hooksPath scripts/hooks`
- **CI workflow** (`.github/workflows/docs.yml`): Runs on every PR:
  - Link checking (lychee) — strict, blocks PR on broken links
  - Markdown linting (markdownlint) — advisory, warns but doesn't block
  - Port validation — strict, blocks PR if doc ports don't match source constants
  - Path validation — strict, blocks PR if doc file paths don't resolve

When changing ports, file paths, or moving files:
- Run `node scripts/validate-doc-ports.mjs` to check port references
- Run `node scripts/validate-doc-paths.mjs` to check file path references
- Run `node scripts/validate-vosk-grammar.mjs` to check all grammar words exist in the Vosk vocabulary
- Update `MAP.md` in the same PR if docs/code are moved (per AFDS v1)

## Windows Toolchain Notes
- Rust builds use the `rust-lld` linker (recommended)
- No VS Dev Shell required - `cargo build` works from any terminal
- `cmake` is required for `opusic-sys` (bundled libopus C compilation used by `opusic-c` for Opus audio decoding)
- OpenXR layer build/test/install instructions: `openxr-layer/README.md`
- IPC smoke test script: `scripts/run-ipc-smoke.ps1`

**Fallback**: If rust-lld fails (rare), use VS Developer PowerShell:
```powershell
# Launch VS Dev Shell, then run cargo
& "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe" -latest -property installationPath | % { & "$_\Common7\Tools\Launch-VsDevShell.ps1" -Arch amd64 }
cargo build
```

### WSL Cross-Compile (Linux → Windows)

This project supports cross-compiling Windows executables from WSL/Linux.

#### Prerequisites

1. **Install system tools**:
   ```bash
   sudo apt update
   sudo apt install lld llvm clang nsis
   ```

2. **Install Windows target**:
   ```bash
   rustup target add x86_64-pc-windows-msvc
   ```

3. **Install cargo-xwin**:
   ```bash
   cargo install cargo-xwin
   cargo xwin --xwin-cache-dir ~/.cache/cargo-xwin  # Download Windows SDK
   ```

4. **Configure global cargo** (`~/.cargo/config.toml`):
   ```toml
   [target.x86_64-pc-windows-msvc]
   linker = "lld-link"
   rustflags = [
       "-Lnative=/home/USER/.cache/cargo-xwin/xwin/crt/lib/x86_64",
       "-Lnative=/home/USER/.cache/cargo-xwin/xwin/sdk/lib/um/x86_64",
       "-Lnative=/home/USER/.cache/cargo-xwin/xwin/sdk/lib/ucrt/x86_64"
   ]

   [env]
   CC_x86_64-pc-windows-msvc = "clang-cl"
   CXX_x86_64-pc-windows-msvc = "clang-cl"
   AR_x86_64-pc-windows-msvc = "llvm-lib"
   CFLAGS_x86_64_pc_windows_msvc = "-imsvc /home/USER/.cache/cargo-xwin/xwin/crt/include -imsvc /home/USER/.cache/cargo-xwin/xwin/sdk/include/ucrt -imsvc /home/USER/.cache/cargo-xwin/xwin/sdk/include/um -imsvc /home/USER/.cache/cargo-xwin/xwin/sdk/include/shared"
   ```
   Replace `USER` with your username.

#### Build Commands

```bash
# Rust workspace (all crates)
cargo build --workspace --target x86_64-pc-windows-msvc

# Tauri app with Windows installer
cd desktop && npm run tauri build -- --target x86_64-pc-windows-msvc
```

Output: `desktop/src-tauri/target/x86_64-pc-windows-msvc/release/bundle/nsis/`

> **Note**: The project's `.cargo/config.toml` sets the linker but relies on your global config for SDK paths.

## Linux Native Build

The project now supports native Linux builds for all core components.

- **System dependencies**: See [docs/getting-started.md](docs/getting-started.md) for required `apt` packages (WebKitGTK, ALSA, etc.).
- **Build**: `cargo build --workspace` works natively.
- **Testing**: `cargo test --workspace` is the primary verification method.
- **Platform-specific exclusion**: The `kiki-elevated-helper` (located in `crates/kiki-elevated-helper/`) is Windows-specific and is automatically excluded from the workspace when building on Linux. It can still be built explicitly on Windows using:
  ```bash
  cargo build -p kiki-elevated-helper
  ```


## Troubleshooting

### "Address in use" error
If you encounter "Address in use" errors when starting the Core or Agent Service, it means a zombie process is still holding the port. Use the following commands in PowerShell to kill them:

```powershell
taskkill /F /IM kiki-cli.exe
taskkill /F /IM bun.exe
```

### VAICOM PRO Integration (Primary)
**VAICOM PRO** is the primary integration method for DCS communication automation.

- **Version**: Verified for 3.0.8.1+
- **Ports**: 33491 (commands), 33492 (state), 44111 (events)
- **Features**: Comm menu automation, Jester AIRIO control, message interception
- **Location**: `crates/kiki-dcs/src/vaicom/`

See [VAICOM Integration Docs](docs/vaicom/README.md) for comprehensive documentation including:
- [Protocol & Ports](docs/vaicom/architecture/protocol-and-ports.md)
- [Dynamic Patching](docs/vaicom/architecture/dynamic-patching.md)
- [vaicom-patcher CLI](docs/vaicom/tools/vaicom-patcher-cli.md)
- [Live Test Guide](docs/vaicom/testing/live-test-guide.md)

## Third-Party Reference Code
The following external projects are available as submodules in `third_party/` for reference:

| Project | Location | Purpose |
|---------|----------|---------|
| **VAICOM-Community** | `third_party/VAICOM-Community/` | VAICOM Pro source code for protocol analysis, Lua scripts, and AIRIO integration |
| **dcs-bios** | `third_party/dcs-bios/` | DCS-BIOS protocol documentation, Lua modules, and address definitions |

**Usage**: When implementing VAICOM or DCS-BIOS features, consult the local source code instead of external GitHub repositories:
- VAICOM Lua scripts: `third_party/VAICOM-Community/VAICOM/Resources/Files/`
- VAICOM protocol handlers: `third_party/VAICOM-Community/VAICOM/Server/`
- DCS-BIOS module definitions: `third_party/dcs-bios/Scripts/DCS-BIOS/lib/modules/`
- DCS-BIOS documentation: `third_party/dcs-bios/Scripts/DCS-BIOS/doc/`

### Adding a New Recipient Class

When adding a new recipient class (e.g., a new DCS entity type), changes
are required in multiple locations. The compiler catches most missing
match arms, but some string-based locations need manual attention.

**Compiler-enforced (exhaustive match):**
1. `crates/kiki-core/src/routing.rs` — `RecipientClass` enum variant
2. `crates/kiki-core/src/routing.rs` — `RecipientClass::Display` impl
3. `crates/kiki-core/src/routing.rs` — `RecipientClass::FromStr` impl
4. `crates/kiki-core/src/routing.rs` — `From<RoutingCategory> for RecipientClass`
5. `crates/kiki-core/src/speech/addressing_policy.rs` — `AddressingPolicy::default_for()`

**If a new RoutingCategory is also needed:**
6. `crates/kiki-core/src/routing.rs` — `RoutingCategory` enum variant
7. `crates/kiki-core/src/routing.rs` — `RoutingCategory::vaicom_reccat()`
8. `crates/kiki-core/src/routing.rs` — `RoutingCategory::requires_ics()` (if ICS-specific)
9. `crates/kiki-core/src/routing.rs` — `RoutingCategory::Display` impl
10. `crates/kiki-core/src/routing.rs` — `RoutingCategory::FromStr` impl

**Manual (not compiler-enforced):**
11. `crates/kiki-core/src/routing.rs` — `define_recipient_classes!` macro invocation (add the new variant; `all_classes()` size is auto-derived)
12. `crates/kiki-core/src/routing.rs` — `RecipientClass::from_category()` string match
13. `intent_definitions/` — new JSON file for the class
14. `intent_definitions/_recipient_map.json` — callsign entries

**Validation:** Run `cargo test -p kiki-core -- routing::tests` to catch
roundtrip and size drift. The `all_classes_is_exhaustive` test will fail
at compile time if a variant is added to the enum but not to the array.
