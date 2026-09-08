# Desktop App, Settings & Toolchain

## Overview

The Kiki desktop app is a Tauri 2 application (`desktop/` frontend, `crates/kiki-desktop/` backend) that embeds the Rust Core as an in-process
library (`Arc<RwLock<CoreRuntime>>`), manages child processes (Rio), handles PTT/audio
input, and publishes settings via a unified config registry backed by `.env` and `settings.json`.
The repository configures `lld-link` for the Windows MSVC target in `.cargo/config.toml`.
Self-hosted Windows CI overrides that default with `link.exe` and initializes the MSVC build
environment explicitly.

## Key Learnings

1. **Core is embedded in-process, not a separate process.**
   Tauri backend source lives at `crates/kiki-desktop/src/` (e.g., `crates/kiki-desktop/src/main.rs`).
   The frontend lives at `desktop/src/`. References to `launcher/src-tauri/` or `src/ui-desktop/` are stale.

2. **Config registry has 36 keys across eight top-level namespaces.**
   The authoritative registry is at `crates/kiki-core/src/config_registry.rs`
   (namespaces: `xai`, `rio`, `core`, `audio`, `dcs`, `services`, `speech`, `vr`).
   Roughly 21 keys carry meaningful defaults — notably `rio.ws-port` -> `"7210"`,
   `rio.audio-port` -> `"8080"`, `core.ws-url` -> `"ws://127.0.0.1:7200"`, plus the
   VR widget anchor/dismiss/stack defaults; see the registry for the full list.
   Secrets (`xai.api-key`) always get `None` defaults. The `ConfigKey` struct holds
   `default_value: Option<&'static str>` for zero-copy efficiency.

3. **App data uses a 4-tier resolution chain.**
   Implemented in `crates/kiki-core/src/paths.rs` via `AppPaths::resolve()`:
   1. `KIKI_DATA_DIR` env var (custom override)
   2. `KIKI_DEV=1` env var or executable inside a `target/` tree -> dev directory
   3. Platform fallback: `%APPDATA%/Kiki/` on Windows, `~/.local/share/kiki` on Linux
   4. Errors fall back gracefully with a descriptive message

   Legacy path (`%APPDATA%/kiki/settings.json`) is auto-migrated to the new canonical path
   (`%APPDATA%/Kiki/config/settings.json`) on first read. `AppMode` variants: `Dev`, `Installed`,
   `Custom(PathBuf)`.

4. **Settings are split: `.env` for API keys, `settings.json` for preferences.**
   `crates/kiki-core/src/dotenv.rs` handles `.env` read/write with comment preservation. The
   desktop `save_settings` command in `crates/kiki-desktop/src/settings.rs` calls
   `AppPaths::resolve().ensure_dirs()` before writing to guarantee all directories exist. The
   Rust `Settings` struct uses manual `Default` impls for non-zero defaults (e.g., `volume: 1.0`,
   `enabled: true`).

5. **Tauri commands follow the `State<'_, T>` access pattern.**
   All Tauri commands that access shared state use `State<'_, T>` parameters. Commands are
   registered in `tauri::generate_handler![]` at `crates/kiki-desktop/src/main.rs`. The
   `VrOverlayHandle` (for VR preview) is stored in Tauri managed state so the
   `update_vr_preview` command in `crates/kiki-desktop/src/commands/vr.rs` can reach it without
   a Core HTTP roundtrip.

6. **Process supervision uses Windows Job Objects with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`.**
   `crates/kiki-runtime/src/supervisor/process.rs` implements `ProcessManager`, re-exported to the
   desktop shell via `crates/kiki-desktop/src/supervisor.rs`. Spawned core and agent processes are
   assigned to the job immediately after spawn, ensuring they die when the desktop app exits.
   `ProcessManager` manually implements `Send + Sync` (safe due to internal Mutex + managed HANDLE
   lifetime).

7. **PTT uses Windows Raw Input API on a dedicated thread; audio uses always-on capture.**
   Global PTT capture avoids hook-based input and uses a preroll ring buffer so there is zero RTT
   on PTT press. `AudioCapture` uses `Arc<AtomicU32>` with f32 bit-packing (`to_bits`/`from_bits`)
   and `Relaxed` ordering for lock-free RMS metering. The bridge audio pipeline connects to
   `ws://localhost:8080/audio`; it reconnects on press if the stream was closed.

8. **Volume migration guard prevents a 5000% bug.**
   Old saves stored volume as `50.0` (integer percent); new code expects `0.5` (0.0-1.0 float).
   The migration pattern: `rawIn > 1.0 ? Math.round(rawIn) : Math.round(rawIn * 100)` on load;
   `inputVolume / 100` on save. This guard lives in `desktop/src/components/audio/AudioPttTab.tsx`.

9. **VR settings hot-reload goes through `VrCommand` enum, not Core HTTP.**
   The `VrOverlayHandle` channel was refactored from `mpsc::sync_channel::<OverlayPayload>` to
   `mpsc::sync_channel::<VrCommand>` with variants `Payload(OverlayPayload)` and
   `UpdateSettings(VrSettings)`. `VrBridge::update_settings()` mutates in-place (preserves
   `ShmProducer`); reconstruction would drop the handle and disconnect consumers.

10. **Local and CI linker selection differ.**
    `.cargo/config.toml` at the repository root sets `linker = "lld-link"` for the Windows MSVC
    target. The self-hosted Windows jobs override it with
    `CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER=link.exe` and run
    `ilammy/msvc-dev-cmd@v1` to initialize the Visual Studio build environment. Do not assume that
    the repository default removes CI's MSVC environment requirement.

11. **Rust CI reuses a persistent local `target/` directory.**
    The self-hosted `rust` job preserves `target/` during checkout and workspace cleanup rather
    than using `Swatinem/rust-cache` or another remote Rust target cache. It runs Rust tests, the
    CLI build, and the IPC smoke test in the same job, with tests and the CLI build sharing
    `target/dev`. A separate self-hosted `e2e` job runs after `rust` and is currently non-blocking.
    See [CI Pipeline Architecture](../../../docs/ci/pipeline-architecture.md) for the canonical job
    topology, cache lifecycle, and measured migration results.

12. **Doc validation is enforced by two zero-dependency Node scripts.**
    - `scripts/validate-doc-ports.mjs` — extracts port constants from Rust/TS source and checks
      all markdown files for mismatches (strict; blocks PR).
    - `scripts/validate-doc-paths.mjs` — validates navigable `[text](path)` links (not inline
      backtick paths) against the filesystem using 4 resolution strategies.
    Run both before any PR that moves files, changes ports, or adds new doc paths. Pre-commit hook
    at `scripts/hooks/pre-commit` provides local fast-feedback.

13. **Frontend type safety: mirror Rust structs manually or use tauri-specta.**
    The `CoreState` / `ContextSnapshot` drift in `App.tsx` caused a blank window crash (unsafe
    `as CoreState` cast silenced TypeScript). Pattern: define TypeScript interfaces that match Rust
    structs field-for-field; avoid `as T` casts on IPC responses. A future improvement is
    `tauri-specta` for auto-generated bindings.

14. **E2E tests connect to the Tauri app via CDP on port 9222.**
    Playwright config uses `baseURL: 'http://tauri.localhost'`. Global setup connects to an
    existing CDP endpoint or starts `cargo tauri dev` from the repo root. All E2E specs live in
    `desktop/e2e/specs/`. CI runs them in the
    separate self-hosted Windows `e2e` job after `rust`; the job currently uses
    `continue-on-error: true`. Build and source checks can verify structure when CDP is
    unavailable, but do not verify the running application's E2E behavior.

## Common Pitfalls

- **Wrong source path**: All Rust backend files are under `crates/kiki-desktop/src/`, not
  `launcher/src-tauri/src/` or `src/ui-desktop/`. Docs or grep patterns using old paths will find nothing.
- **Rebuilding VrBridge on settings change**: Calling `VrBridge::new()` or `VrBridge::with_settings()`
  at runtime drops the `ShmProducer`, disconnecting all consumers. Always use
  `update_settings(&mut self)` in-place.
- **WS mutex deadlock in BridgeClient**: The background audio streaming task holds the WS lock
  across `ws.send().await`; `stop_audio_streaming()` waits for the same lock while holding the
  BridgeClient mutex. This freezes the PTT event loop. Fix: dedicated WS writer task via `mpsc`
  channel (`AudioCommand::Send(bytes)`, `AudioCommand::Stop`).
- **Volume units inconsistency**: Rust/Tauri `audio.input-volume` config key is 0.0-1.0; old UI
  code saved 0-100. Always apply the migration guard when reading saved settings.
- **Adding a remote Rust cache to CI**: Current self-hosted CI deliberately retains the workspace
  `target/` directory on local disk. Reintroducing a remote cache changes the measured strategy
  and must be evaluated against [CI Pipeline Architecture](../../../docs/ci/pipeline-architecture.md).
- **`cargo check` before `cargo test` is redundant**: `cargo test` compiles everything `check`
  would; having both wastes ~2-3 minutes per CI run.
- **Docs link checking is strict in CI**: `lychee` runs in strict mode on PRs. Broken markdown
  links block merge. Run `node scripts/validate-doc-paths.mjs` locally before pushing.

## Related Docs

- [Architecture Overview](../../../docs/arch/overview.md)
- [Desktop Frontend README](../../../desktop/README.md)
- [Getting Started Guide](../../../docs/getting-started.md)
- [CI Pipeline Architecture](../../../docs/ci/pipeline-architecture.md)
- [Documentation Standard](../../../docs/guidelines/documentation-standard.md)
- [VR Overlay SHM Protocol](../../../docs/ipc/vr-overlay-shmem.md)
