# Getting Started

For a first device-free run, build Go Rio with the Go version in
[kiki-rio/go.mod](../kiki-rio/go.mod) and follow the
[isolated deterministic service instructions](../kiki-rio/README.md#isolated-deterministic-rio).
The full desktop and DCS setup below adds platform and simulator dependencies.

For macOS and iPhone debugging, use the [Apple development verification guide](guidelines/apple-development-verification.md) to choose a fixture, exercise a signed device, and interpret the result.

## Offline macOS preparation

For device-free development, use the [isolated deterministic Go Rio service](../kiki-rio/README.md#isolated-deterministic-rio).
Use `npm run validate:macos-preparation` for aggregate offline preparation checks.
After the desktop tests pass, the production build checks TypeScript once
and runs Vite only if that check succeeds. To check types independently,
run `npm run typecheck:desktop`.
The default `validate:local` includes native-feature tests that require a Vosk library.

### macOS Frontend and Integration lifecycle

Run this check from an active macOS login session with Xcode, the declared
Node/npm versions, installed desktop dependencies, and materialized Git LFS
assets. Stop the desktop dev server to free the debug web port. Run with
DCS and Rio stopped so the stock Integration process has no live peers.

```sh
cargo build --locked -p kiki-desktop --no-default-features --bin kiki-frontend --bin kiki-integration
mkdir -p .ephemeral
node scripts/macos-product-lifecycle/run.mjs target/debug .ephemeral
cargo test --locked -p kiki-api --test integration_admin_process
cargo test --locked -p kiki-runtime application::settings_session
npm --prefix desktop test -- --run src/__tests__/SettingsPresentation.test.tsx
npm run validate:macos-preparation
```

The driver launches the two debug products with a disposable target and serves
a small probe to their WebViews. The probe invokes the products' Tauri commands.
The driver checks that Frontend settings commands are denied. It commits a
repair through Integration's local configuration command while Integration's
HTTP bind is blocked, verifies that the repaired endpoint stays unavailable
until explicit restart, and checks Core health. It closes and reopens
Frontend's read-only observation attachment and checks both ends of the
retired Unix socket. Frontend Quit preserves
Integration. Integration Quit removes the
administration socket and releases the three Core listeners.

The process receipts record both PIDs and their `KIKI_DATA_DIR` values. The
independent-root control gives Frontend a second disposable root and checks
that local target selection refuses. Successful local administration requires
both processes to select the same Integration target root. Frontend writes its
preferences in the sibling Frontend settings directory. The driver
uses a disposable home for Frontend activation, disables joystick listening,
and removes its roots while retaining per-process diagnostics in the requested
output directory. Use a macOS test account with a short home path. The full
activation socket path under the disposable home must fit in 103 UTF-8 bytes.

Run both binaries from the same candidate revision. The Runtime suite uses
injected adapters to check temporary-action cancellation and cleanup. The
Desktop suite checks how Integration Settings presents unsupported operations.
Stock Integration still initializes its normal audio output. Record the
revision and platform with the run result. Physical focus, live DCS and device
behavior, Windows tray and OpenXR, and iOS Simulator and signed-device behavior
require separate qualification. Windows and Linux can use local configuration
under guarded custody where the administration transport is unavailable.
iOS has no local Integration administration. See the
[application lifecycle specification](specs/application-roles-and-lifecycle.md#app-03--safe-defaults-and-recoverability).

## Platform qualification scope

The accepted [CI platform decision](adr/ci-platform-ownership-and-merge-gates.md#platform-and-application-ownership)
assigns Linux portable, Windows native, ARM64 macOS and unsigned ARM64 iOS
Simulator qualification. The [CI migration boundary](ci/pipeline-architecture.md#platform-migration-contract)
distinguishes implemented checks from required replacements. Use the existing
commands below and in [package.json](../package.json) until each implementation
updates its local/CI command owner together; this documentation change adds no
new validation command or native qualification claim.

Offline macOS preparation does not replace default-feature/native qualification.
iOS compile/link, Simulator execution, physical-device media and signing remain
separate evidence under the [remote-client guide](ipc/remote-client.md#ios-build-install-and-run).
The migration does not add full Linux GUI, Intel Mac or physical-device CI.
Apple CI checks fresh included usage and the bounded standard-runner cost before
each explicitly released attempt, flagging likely overage. Billing settings stay
unchanged; included usage is shared and standard charges may apply after it is
consumed. Larger-runner upgrades and unbounded retries are outside this policy.

The [Apple qualification workload](ci/pipeline-architecture.md#apple-qualification-workload)
provides the manual no-wrapper ARM64 command, resource prerequisites, retained
diagnostics and evidence boundary. Its portable controller tests can run with
`node --test scripts/apple-qualification.test.mjs`; those tests do not execute
macOS media or compile the Simulator app. Qualification runs the desktop binary
test target, both offline native journeys and separate native application
lifecycle checks before unsigned Simulator app/library-test linking.

Full Apple and Windows desktop E2E have independent explicit manual entrypoints;
clean release-profile qualification uses the manual RC coordinator. These heavy
workloads do not run on ordinary PRs, pushes or recurring schedules. Follow the
[CI activation procedure](ci/pipeline-architecture.md#apple-qualification-workload).
Ordinary local/macOS preparation commands remain separate and do not establish
release artifact startup or unsigned Simulator release linking.

## Prerequisites

### Required Software

| Software | Version | Purpose |
|----------|---------|---------|
| [DCS World](https://www.digitalcombatsimulator.com/) | Latest | Flight simulator |
| [DCS-BIOS](https://github.com/DCS-Skunkworks/dcs-bios) | Latest | Cockpit telemetry export |
| Go | [Declared Go version](../kiki-rio/go.mod) | Standalone and bundled Rio service |
| [Node.js](https://nodejs.org/) | [Declared Node baseline](../package.json) | JavaScript tooling and compatibility fixtures |
| [Rust](https://rustup.rs/) | [Pinned toolchain](../rust-toolchain.toml) | Core service build |
| [cmake](https://github.com/Kitware/CMake/releases) | 3.20+ | Build tool for C/C++ dependencies |
| Git LFS | Latest | Vosk runtime and test asset materialization |


Use the exact Node release in the root manifest's `volta.node` and its
`packageManager` npm baseline for qualification. Package engine ranges describe
compatible releases; they do not replace these exact build inputs. Rustup reads
`rust-toolchain.toml` automatically from this repository. Check `node --version`,
`npm --version`, `rustc --version`, and `cargo --version` before validation.
`npm run validate:toolchain` checks the exact Node/npm inputs without requiring
installed packages; both aggregate validation commands run it first.
See [CI build inputs](ci/pipeline-architecture.md#build-inputs-and-toolchain-qualification)
for runner requirements and the coordinated update procedure.

`npm run test:qualification` runs the portable controller regressions included in
both local aggregates. It needs the declared Rust toolchain and materialized LFS
fixtures as well as the Node/npm baseline. These checks exercise gates, setup,
current output validation and failure handling without running heavy native or
RC qualification. Hosted PR/push CI uses separate explicit test lists; see the
[controller scope](ci/pipeline-architecture.md#apple-qualification-workload) and
[package scripts](../package.json) for the respective owners.

### Windows-Specific Requirements

Windows builds with default features and the [desktop role build](#windows-desktop-roles)
both require the native Vosk library. `--no-default-features` on `kiki-desktop`
leaves `kiki-runtime` defaults enabled, including `vosk-recognition`.
From the repository root, use either command to prepare the library and the
model for local recognition in their default locations:

```powershell
git lfs pull
# Or refresh only the Vosk distribution:
scripts/download-vosk.ps1 -Force
```

If `VOSK_LIB_DIR` is set, materialize the five required files in that directory or
unset the override before using the default assets.

See [Vosk Library Configuration](../crates/kiki-speech/architecture.md#vosk-library-configuration)
for the required files and `VOSK_LIB_DIR` override. The recognizer model directory is
`VOSK_MODEL_PATH` (registry key `speech.vosk-model-path`, default
`third_party/vosk-model-small-en-us-0.15`).

The repository configures `lld-link` for the Windows MSVC target in
`.cargo/config.toml`. Build from the repository root so Cargo applies that
configuration:

```powershell
cargo build --locked --workspace
```

**Note**: MSVC build tools are still required. Declared GitHub-hosted Windows
CI overrides the configured linker with `link.exe` and initializes the MSVC
build environment explicitly through the hosted setup below.

The [hosted Windows setup action](../.github/actions/setup-windows-native/action.yml)
prepares declared Rust, x64 MSVC and pinned sccache with the GitHub Actions backend.
Callers install declared Node, prepare private native data before installing
dependencies, and materialize LFS assets before invoking it. The action selects
checkout-local Vosk assets, verifies native tools and records image, tool, SDK and
runtime provenance in `logs/windows-hosted-setup.json`. Desktop execution requires
a nonzero installed WebView2 Runtime version; Edge alone does not satisfy it.
Missing prerequisites fail setup. This setup evidence does not establish native
test execution or permission to retire an existing runner.

Compiler caching defaults to read-only. The `cache-write` input permits writes
only for a push or manual invocation on `main` whose actual checkout matches the
event SHA; requesting writes for another candidate fails setup. Leave this input
false for PRs and other candidate revisions. The `cache-namespace` input can
isolate a cold-cache qualification. Dependency download caches stay separate,
and every required build and test still runs on cache misses. Preserve the
setup report, sccache statistics and native startup/cleanup diagnostics as run
artifacts before a hosted VM is disposed; retained machine-local paths alone
are insufficient qualification evidence. See the
[CI architecture](ci/pipeline-architecture.md) for migration and invocation policy.

### macOS native tests

Kiki supports Apple Silicon (arm64) Macs only. Intel Macs are not supported.

Install Xcode Command Line Tools, then materialize the native library, shared
speech model, and test fixtures with `git lfs pull`. Run `npm run validate:local`
for the default-feature suite, including real Vosk recognition tests.

For library-only recovery, use `bash scripts/download-vosk-macos.sh`; see the
[macOS Vosk setup tool](tools/vosk-macos-setup.md). No Python installation or
manual runtime-library environment setting is needed. `VOSK_LIB_DIR` remains
available for a custom library; see
[Vosk Library Configuration](../crates/kiki-speech/architecture.md#vosk-library-configuration).

### Linux/WSL Prerequisites

Native Linux build is supported for the Core and CLI. For the Tauri GUI, the following system dependencies are required:

```bash
# Tauri 2.0 dependencies
sudo apt install libwebkit2gtk-4.1-dev libappindicator3-dev librsvg2-dev \
  libgtk-3-dev libsoup-3.0-dev libjavascriptcoregtk-4.1-dev

# Build Tools
sudo apt install cmake


# Audio (cpal/ALSA)
sudo apt install libasound2-dev pkg-config

# PTT Input (gilrs)
# User must be in 'input' group for joystick/gamepad capture:
sudo usermod -aG input $USER
# Log out and back in for group change to take effect
```

### DCS-BIOS Setup

1. Download and install DCS-BIOS from the [GitHub releases](https://github.com/DCS-Skunkworks/dcs-bios/releases)
2. Run the installer or manually copy to `%USERPROFILE%\Saved Games\DCS\Scripts\DCS-BIOS\`
3. Add the following to your `Export.lua`:

```lua
dofile(lfs.writedir()..[[Scripts\DCS-BIOS\BIOS.lua]])
```

1. Verify DCS-BIOS is working:
   - Start DCS World
   - Load a mission with F-14B
   - Check that UDP multicast is active on `239.255.50.10:5010`

---

## VAICOM PRO Setup

Kiki integrates with DCS World via [VAICOM PRO](https://www.vaicompro.com/) (version 3.0.8.1+).

### Prerequisites
- DCS World installed and configured
- VAICOM PRO 3.0.8.1 or later installed
- DCS-BIOS export script installed (for telemetry)

### Port Configuration
VAICOM PRO uses three UDP ports:
- **33491 (Command)**: Send commands to VAICOM
- **33492 (State)**: Legacy state output for standalone diagnostics
- **44111 (Events)**: Legacy radio output for standalone diagnostics

Core receives state and radio messages through the
[producer bridge](ipc/vaicom-dcs-udp.md#producer-bridge-transition).

### Configuration
1. Install VAICOM PRO in DCS
2. Launch DCS World
3. Launch `kiki-cli`, `kiki-headless`, or the desktop runtime alongside Rio
4. Kiki will automatically connect to VAICOM

For detailed integration information, see [crates/kiki-dcs/src/vaicom/README.md](../crates/kiki-dcs/src/vaicom/README.md).

---


## Installation

### 1. Clone the Repository

```bash
git clone https://github.com/ryumiel/kiki.git
cd kiki
```

### 2. Install Dependencies

```bash
# Run from the repository root with the declared Node/npm baseline.
# Root tooling is required for generated-binding and documentation checks.
npm ci
npm --prefix desktop ci
```

### 3. Build the Rust Workspace

```bash
# Windows: Repository config selects lld-link for the MSVC target
# Linux: Ensure prerequisites above are installed
cargo build --locked --workspace --release
```


### 4. Configuration

Kiki stores configuration in `<app-data>/config/`:
- `.env` — API keys and service URLs (secrets)
- `settings.json` — User preferences (audio, DCS paths, services, xAI voice/model)

**Choose a Rio provider**:

- `-provider deterministic` needs no provider credentials.
- `-provider openai` uses `RIO_CODEX_AUTH_PATH` to select a
  [private Codex credential file](../kiki-rio/README.md#openai-personal-route).
  Supply the absolute file path.
- `-provider grok` requires a nonblank `XAI_API_KEY`.

**Starting Rio directly:** For [protected OpenAI or Grok General](../kiki-rio/README.md#protected-openai-and-grok-general),
set the provider variable above in the host process environment before starting
Rio with `-pairing-profile`. This also applies to the managed service launched
with `kiki-rio start`. Rio does not load Kiki's `.env` file.

**When Kiki launches Rio:** The supervisor passes the selected provider's
variable to the child process. For OpenAI, Integration uses the path in its
Rio preferences. The native Frontend's General launcher uses a nonempty
`RIO_CODEX_AUTH_PATH` or defaults to `.codex/auth.json` under the user's home
directory. For Grok, the supervisor uses the nonblank `XAI_API_KEY` saved in
`<app-data>/config/.env` first, then checks its own environment.

To save the Grok key for supervised launches, stop the runtime owner first:

```bash
cargo run --bin kiki-cli -- config set --offline xai.api-key sk-your-key-here
```

**View all configuration keys**:

```bash
cargo run --bin kiki-cli -- config list
```

See [Inspect persisted configuration with kiki-cli](tools/kiki-cli-configuration.md)
for how to interpret settings and secret status. Offline mutations
require the runtime owner to be stopped. A plain `config set` requires the live
Integration adapter and never falls back to direct writes.
See the CLI output (or `CONFIG_KEYS` in `crates/kiki-core/src/config_registry.rs`)
for the authoritative set — it is the single source of truth the desktop
settings panel and `.env` resolution share.

**Common configuration tasks**:

```bash
# Set audio volume (0.0 to 1.0)
cargo run --bin kiki-cli -- config set --offline audio.input-volume 0.75

# Get current value
cargo run --bin kiki-cli -- config get xai.api-key
# Output: (configured)
```

**Set xAI voice/model preferences** (stored in `settings.json`):

Use the shared settings screen or, while the owner is stopped:

```bash
cargo run --bin kiki-cli -- config set --offline xai.voice Ara
cargo run --bin kiki-cli -- config set --offline xai.model grok-3
```

The Integration-supervised Grok DCS session reads these preferences from
`settings.json`. Saving preferences persists the spelling you enter. Rio needs a
restart to use a different model or voice. Changing only an equivalent model
spelling, such as `grok-2-realtime` to `grok-voice-3.0`, adds no restart
requirement and preserves any restart already pending. The offline command
saves the file without restarting Rio. These preferences do not supply the
Grok API key.

**Configure PTT speech timeout** (stored in `settings.json`):

Use the shared settings screen or `config set --offline speech.session-timeout 20`
with the registry's actual key shown by `config list`. The owning field defaults
to 20 seconds with bounds 5–120. Invalid mutations reject without clamping or
replacing the saved document. See the
[settings owner](specs/application-roles-and-lifecycle.md#app-02--one-configuration-authority)
for format/recovery and unsafe-downgrade behavior.

See [App Data Directories](#app-data-directories) for config file locations.

---

### Windows development worktree caches

Run the [lockfile-based installs](#2-install-dependencies) in each worktree
with the declared Node and npm versions. npm normally reuses the Windows
developer account's download cache at `%LOCALAPPDATA%\npm-cache` across
worktrees. Each worktree has its own root, Desktop, and Rio `node_modules`.
Keep Cargo's output separate as well. By default each worktree uses its own
`target/`.

From the root of each worktree, check the effective npm download cache:

```powershell
npm config get cache
npm --prefix desktop config get cache
cargo metadata --locked --no-deps --format-version 1 |
  ConvertFrom-Json | Select-Object -ExpandProperty target_directory
```

The npm paths should match across packages and worktrees. If they differ,
check `NPM_CONFIG_CACHE` and the npm configuration used by each install for
an override. Cargo's `target_directory` should differ between worktrees.
If you set `CARGO_TARGET_DIR`, give each worktree a separate output directory.

For Rust builds, install [sccache 0.20.1](https://github.com/mozilla/sccache/releases/tag/v0.20.1)
for your Windows architecture. Compare `Get-FileHash -Algorithm SHA256` on
the archive with its matching release checksum before extracting it. Put
`sccache.exe` in a directory on your user `PATH`, such as `$HOME\.cargo\bin`,
and run `sccache --version` to confirm the version.

Merge these entries into the developer account's
`$HOME\.cargo\config.toml`. If you already have either table, add or update
its keys in place.

```toml
[build]
rustc-wrapper = "sccache"

[env]
SCCACHE_ALLOW_INCREMENTAL = "1"
SCCACHE_BASEDIRS_VERBATIM_ENV_DEPS = "CARGO_MANIFEST_DIR,CARGO_MANIFEST_PATH"
```

Keep Cargo incremental compilation enabled for normal edit and rebuild
cycles. With `SCCACHE_ALLOW_INCREMENTAL=1`, crates using incremental
compilation build normally and bypass sccache. Eligible nonincremental
compiles can use the shared cache. A warm worktree may already have fresh
Cargo outputs, in which case Cargo has no compilation to send to sccache.

```powershell
sccache --show-stats
cargo build --locked -p kiki-desktop-contracts --lib -vv
sccache --show-stats
```

Check the verbose Cargo invocation for the wrapper and compare the hit,
miss, and non-cacheable counts before and after a build that compiles
something. `Cache location` reports the effective local disk directory.
The default is `%LOCALAPPDATA%\Mozilla\sccache\cache` on Windows.

Absolute checkout paths can limit hits across worktrees. If you set
`SCCACHE_BASEDIRS` for a controlled comparison, keep the verbatim
environment keys above so crates that embed an absolute manifest path
keep that path in the cache key. See the
[sccache Rust cache limitations](https://github.com/mozilla/sccache/blob/v0.20.1/docs/Rust.md).
The developer account setup is separate from the
[GitHub Actions cache configuration](ci/pipeline-architecture.md#hosted-compiler-cache).

## App Data Directories

Kiki Frontend and Kiki Integration resolve their own protected settings
through [AppPaths](../crates/kiki-core/src/paths.rs). Integration keeps its
administration identity, credential, runtime configuration, writer lock, and
management address tied to its protected root.

| Context | Integration root | Frontend root |
|---------|------------------|---------------|
| Windows installed | `%APPDATA%/Kiki` | `%APPDATA%/Kiki-frontend` |
| macOS and Linux installed | `$XDG_DATA_HOME/kiki`, or `$HOME/.local/share/kiki` | `kiki-frontend` beside the Integration root |
| Windows and Linux development | A checkout-specific directory under `kiki-dev` beside the installed root | The same name with a `-frontend` suffix |
| macOS development | A short checkout-specific directory under `$XDG_DATA_HOME` or `$HOME` | The same name with a `-frontend` suffix |
| Custom | The absolute root selected by `KIKI_DATA_DIR` | A sibling with `-frontend` appended to the custom root's name |

A nonblank `KIKI_DATA_DIR` selects the custom context first. Otherwise
`KIKI_DEV=1` and `cargo run` use the source checkout.
Binaries under a checkout's `target/debug` or `target/release` also use the
development context. Other launches use the installed context.
Use the same context for Integration initialization, ordinary startup,
lifecycle commands, and Frontend's local Integration observation. Development
and installed Integration use distinct administration identities. Running both
Core runtimes concurrently requires noncolliding Core port overrides. Frontend
retains its existing single-window activation behavior.

Set `KIKI_LOG_DIR` to save Rust application diagnostics to files in a separate
directory while keeping console diagnostics. Set `KIKI_SESSION_DIR` to write
new runtime session history to a separate directory. With no session override,
new history stays under the Integration root's `sessions/` directory. Both
overrides are process environment variables read at startup, so relaunch the
app to apply them. Changing either destination leaves the other destination,
protected settings, and administration target intact. Existing history stays
where it was written. Session history reads regular JSONL files. On macOS and
Windows, a diagnostic override inside the Integration root needs an initialized
identity. Until then, that override is reported and diagnostics stay on the
console. For example, in PowerShell:

```powershell
$env:KIKI_LOG_DIR = 'D:\KikiOutput\logs'
$env:KIKI_SESSION_DIR = 'D:\KikiOutput\sessions'
```

Integration also owns its per-aircraft bindings and runtime state. In
development, DCS backup and patcher data stay with the checkout under
`.kiki-dev`. DCS backups keep their own override documented in the
[backup runbook](tools/dcs-backup-cli.md).

### Core Network Environment Variables

Core reads network settings in this order: process environment, `.env`,
then registered defaults. To persist a setting, stop the runtime that owns
the configuration (Integration, CLI, or headless), then use
`kiki-cli config set --offline <key> <value>`. The standalone CLI rejects
live writes. For example, to restore the loopback bind address from the
repository root:

```bash
cargo run --bin kiki-cli -- config set --offline core.bind-addr 127.0.0.1
```

| Variable | Purpose | Default |
|----------|---------|---------|
| `CORE_BIND_ADDR` | Bind address for HTTP and WS listeners. **IPv4 literal only** — the CLI, UI, and configuration reader reject hostnames (including `localhost`) and IPv6 literals. | `127.0.0.1` |
| `CORE_WS_URL` | Core endpoint for direct clients such as the [IPC test client](../tests/fixtures/ipc/utils/ws-test-client.ts). CLI/UI entry requires `ws://` or `wss://`. Integration removes this variable and `CORE_HTTP_URL` when launching supervised Rio. | `ws://127.0.0.1:7200` |
| `CORE_WS_PORT` | Core control WS listener port. | `7200` |
| `CORE_HTTP_PORT` | Core HTTP/SSE listener port. | `7201` |
| `CORE_AUDIO_WS_PORT` | Core dedicated audio WS listener port. | `7202` |
| `CORE_ENABLE_CAPABILITY_STREAM` | Enable runtime emission of capability snapshots. The `.env`/env reader accepts `1`/`true`/`yes`/`on` (case-insensitive); the CLI accepts only `true`/`false`. | `false` |

Invalid values from `.env` or process env are logged and fall back to
the registered default so the runtime always has a parseable snapshot
— see `parse_bind_host` / `parse_port` in `config_registry.rs`.

### Examples

```bash
# Use default installed location
# Windows: C:\Users\YourName\AppData\Roaming\Kiki
# Linux: ~/.local/share/kiki
kiki-cli config list

# Force development mode for the current checkout
KIKI_DEV=1 cargo run --bin kiki-cli

# Use custom location
KIKI_DATA_DIR=/mnt/data/kiki cargo run --bin kiki-cli
```

Custom configuration locations must provide a protected ownership namespace.
The [storage guard](../crates/kiki-core/src/README.md#configuration-storage-primitive)
checks the root and its ancestors and refuses unsafe or unverifiable protection;
it does not silently weaken permissions or fall back to another location. Prefer
a directory within the current user's protected profile. A shared writable parent
can invalidate an otherwise private child directory.

---

## Windows desktop roles

For scripted Integration Show/Hide/Quit/Status and captured release output,
see the [lifecycle CLI guide](tools/integration-lifecycle-cli.md).

Prepare the [Windows Vosk assets](#windows-specific-requirements) first.
Build both roles from the repository root with
`cargo build --locked -p kiki-desktop --no-default-features --bin kiki-frontend --bin kiki-integration`.
For VR draft preview, also build the sibling renderer with
`cargo build --locked -p kiki-vr-compositor --bin preview`. The Windows NSIS
bundle builds and installs that renderer alongside the desktop executable.
Set the same absolute `KIKI_DATA_DIR` in both launch environments to select a
custom context. See [App Data Directories](#app-data-directories) for the two
protected roots and the output overrides.
Before the first Integration launch, run
`target\debug\kiki-integration.exe --initialize-identity`. For a matching
pending identity, run `--finish-pending-identity` instead while Integration is
stopped. Ordinary launch refuses absent or invalid identity. Start the debug Vite
assets separately with `npm --prefix desktop run dev`, then run
`target\debug\kiki-integration.exe` and `target\debug\kiki-frontend.exe` in
separate terminals. In Frontend's **DCS observation**, choose the observation
source and select the local Integration. Edit cockpit settings in Kiki Integration.
Closing Integration hides its window. The notification-area menu and the native
Integration menu both offer **Show Integration window** and **Hide Integration
window** for the running instance. Select **Quit Integration** to stop it. If the notification area is unavailable, Integration opens its window
with the menu available. Launch `kiki-integration.exe` again to show the existing
window after X or Hide; this does not start another runtime. Minimize/restore
keeps the same window and runtime. Closing Frontend retires its own attachments
and leaves Integration running.

Windows Integration can attach to the same-account standalone deterministic
Rio service while Frontend is closed. Choose **Start or reuse local Rio** from
the **Integration** menu or start the service with the
[managed Rio CLI](../kiki-rio/README.md). Integration selects its voice path
when the runtime starts. If you start managed Rio later, restart the runtime
or quit and reopen Integration to attach. Hold the configured TX4 control, say
“start conversation,” and release it. Use TX4 to speak to Rio during the
conversation. **Quit Integration** detaches its voice connection. Choose **Stop local Rio…** from the
**Integration** menu to stop the service.

## Running the System

For supervised Rio on Windows, [build the Go executable](../kiki-rio/README.md#build-and-run)
from the `kiki-rio/` directory with `go build ./cmd/kiki-rio`. Skip the
standalone `go run` command. Integration looks for `kiki-rio.exe` beside
`kiki-integration.exe` first, then for `kiki-rio/kiki-rio.exe` under the
workspace root.

Open [Windows Integration](#windows-desktop-roles) and use
**Dashboard → Rio → Start**. The **Start or reuse local Rio** menu item
is for the separate managed service.
[Integration](arch/overview.md) connects to its local Core and publishes
scoped capabilities to Rio. It launches its own Rio on a private loopback
port. Skip the separate Core and standalone Rio commands below for this path.

To run Core separately, choose the CLI or headless runtime. The second
terminal is optional for a standalone General session.

### Terminal 1: Runtime-backed CLI (`kiki-cli`)

```bash
cargo run --bin kiki-cli
```

**Expected output:**
```
Starting Naval Aviation Core...
Ready. Press Ctrl+C to stop.
```

The CLI reports `Ready` after binding the control WebSocket and HTTP listeners.
If either bind fails, it names the listener and exits with a nonzero status.
If only the dedicated audio WebSocket port is occupied, Core stays ready and
logs that dedicated audio IPC is disabled.

### Alternative: Headless Runtime (Full Mode)

For VR-only pilots or deployments without a desktop UI, use the headless binary which runs the full flight assistant (audio capture, PTT, speech recognition, VR overlay) without Tauri:

```bash
cargo run --bin kiki-headless
```

**Expected output:**
```
[INFO] Headless mode ready. Press Ctrl+C to stop.
```

The headless binary provides:
- Full audio capture and PTT handling
- Local Vosk speech recognition
- VR overlay (Windows, when OpenXR runtime is available)
- HTTP API on port 7201 (override via `CORE_HTTP_PORT` in `.env`) and WebSocket server on port 7200
- Graceful shutdown via Ctrl+C

**Feature flags** (`kiki-headless` forwards these to `kiki-runtime`):
- `audio-hardware` (default): Enables cpal/opus audio capture and playback
- `gamepad` (default): Enables gilrs joystick/gamepad PTT input
- `vosk-recognition` (default): Enables local Vosk recognition

Build without audio hardware, gamepad and Vosk (features are disabled transitively):
```bash
cargo build --locked -p kiki-headless --no-default-features
```

For explicit simulation, use `-- --simulate ready` with an IPC test token. See
[headless simulation](../crates/kiki-headless/README.md) for setup.
The default binary without `--simulate` retains the normal runtime composition.

### Portable Rust feature selection

CLI and headless builds forward their hardware features explicitly. A
portable selection names its packages and disables their defaults; do not use
full-workspace `--no-default-features` as the Linux coverage policy.

```bash
cargo test --locked -p kiki-core -p kiki-api -p kiki-dcs -p kiki-speech -p kiki-runtime -p kiki-tools -p kiki-cli -p kiki-test-util -p kiki-headless --no-default-features --features kiki-tools/scenario-yaml
cargo build --locked -p kiki-cli --bin kiki-cli -p kiki-headless --bin kiki-headless --no-default-features
```

These commands select the portable Rust crates and CLI/headless products; they
do not build a Linux Tauri app or establish complete CI coverage by themselves.
Actual Linux tray registration, window visibility/focus and D-Bus GUI effects
are outside this portable qualification. Existing platform predicates and the
five filesystem-read bootstrap assertions retain only their narrow proof;
supported desktop native obligations remain separate. Captured compatibility
still requires the existing private baseline and is pending when it is absent.
The [CLI feature contract](../crates/kiki-cli/README.md#runtime-features)
owns available forwarding flags. Other selected packages can still enable
features through Cargo's additive dependency resolution; inspect the resolved
selection and use the [coverage guard](ci/pipeline-architecture.md#coverage-evidence-validation)
for the declared lane obligations.

Current Cargo metadata, executable discovery and complete outcomes drive portable
collection; no archived member/count list needs refresh. The collector keeps
YAML-enabled/disabled and same-binary fallback assertions, reports collection only,
and cannot establish unverified captured compatibility or native/RC qualification.
Retain Windows responsibilities until a specific current replacement is accepted.

### Terminal 2: Rio

To run standalone Go Rio v4 in General mode with the deterministic provider, use
the following command. Linux qualification covers shared logic and fixtures.

```bash
cd kiki-rio
go run ./cmd/kiki-rio -provider deterministic
```

The process prints its own listening address. This General session runs
independently of Core. For live voice, use a
[protected OpenAI or Grok launcher](../kiki-rio/README.md#protected-openai-and-grok-general)
with a paired native client. The native Frontend registers the General definition
before voice Start. For [Fallon Training](../kiki-rio/README.md#fallon-training),
select and Start the drill, then Start voice separately.

### Edit General settings

Pair Frontend and Integration with the same Rio. In Frontend, open
**Native conversation** and choose **Settings** → **Conversation prompts**. In Integration,
open **AI provider** in Settings. Check the Rio identifier before editing.
Everyone paired with that Rio can read and edit **User Profile**, **AI Persona**
and **Response Detail**. Choose **Save to Rio** to apply all three to the next
turn. No voice Start, registration or Git setup is required. DCS prompts
are saved separately on this device.

If another client saved first, compare the confirmed values with your draft.
Choose **Use Rio settings** to discard your edits or **Keep my edits** and
save again. If the reply was lost, reconnect to the same Rio and use
**Reload from Rio** to check the current values. Unsaved edits are temporary
and never follow you to a different Rio. See the
[General handoff checks](specs/shared-rio-conversation.md#verify-a-change-during-speech).

---

## Verification

### 1. Check IPC Connection

Run the isolated control/state IPC smoke on Windows 10 or later:

```powershell
npm ci
cargo build -p kiki-headless --bin kiki-headless --no-default-features --locked
# Defaults to target/debug/kiki-headless.exe.
powershell -NoProfile -File scripts/run-ipc-smoke.ps1
# Or supply an already built headless binary:
powershell -NoProfile -File scripts/run-ipc-smoke.ps1 -BinaryPath target/dev/debug/kiki-headless.exe
# Manual/on-demand sentinel, failure, timeout and cancellation qualification:
# Use the binary produced by the default-directory build above.
node scripts/ipc-smoke.windows.test.mjs target/debug/kiki-headless.exe
```

The smoke connects a Node test peer to headless Core in simulation mode and verifies an
authenticated handshake, synchronized state and a correlated successful tool
result. It does not qualify normal app/CLI bootstrap, audio, live DCS, devices or
cloud providers. Install the root npm dependencies before running it. Each attempt
prints a unique `logs/ipc-smoke-<id>/` directory; `-LogDirectory` selects a new,
absent directory and `-TimeoutSeconds` bounds the protocol test (default 30).
Diagnostics survive success and failure. Credentials remain process-local.
Windows job containment stops only owned descendants, including when its parent
shell is forcibly terminated. Missing containment fails before peers start.

Regular CI runs the ordinary isolated smoke with dynamic loopback ports; it
reserves no default-port sentinels, so Kiki and DCS can remain running. The
stronger qualification is manual/on-demand and is required when a change affects
isolation, endpoint selection or ownership, containment, or process cleanup.
For that explicit qualification only, default Core/Rio and simulator ports must
be free so the harness can occupy them with sentinels. If a port is occupied,
stop and arrange a suitable execution window; never stop its existing owner.
A successful qualification proves zero traffic to the sentinels and owned
cleanup across its positive, negative, timeout, and cancellation cases. Retain
the per-case logs as change evidence. Do not infer authentication readiness from
a connection log line. See [CI smoke coverage](ci/pipeline-architecture.md#isolated-ipc-smoke-qualification).

### 2. Test with DCS World

1. Start [Core](#running-the-system) and keep it running.
2. Load an F-14B Tomcat mission in DCS World.
3. During the mission, run this command from the repository root in a
   second terminal with access to the running Core:

   ```bash
   cargo run --bin kiki-cli -- status
   ```

4. Under `Sources:`, check the `DCS-BIOS` row. `connected` means Core is
   receiving fresh telemetry. If it reads `stale` or `disconnected`, check
   the [DCS-BIOS setup](#dcs-bios-setup).

### 3. Test Voice Commands

In [Windows Integration](#windows-desktop-roles), check the voice path you use:

- **Local recognition:** Open **Voice HUD**. Hold the configured push-to-talk
  (PTT) control, speak a command, then release it. Check **PTT Status** during
  capture and compare the new **Last Recognition** transcript with what you said.
- **Supervised Rio:** In **Dashboard → Rio**, check that the selected provider
  shows **Ready for PTT**. Use PTT to ask a question and confirm that Rio replies.
  If the provider is unavailable, [check the supervised Rio connection](#check-the-supervised-rio-connection).

Check **Monitor & Debug → Action Feed** for action feedback only when a tool
event occurs. A voice exchange without a tool call can leave the feed empty.

---

## Troubleshooting

### Rust Build Fails

**Symptom:** `link.exe` errors

**Fix:** From the repository root, confirm `.cargo/config.toml` still selects
`lld-link` for `x86_64-pc-windows-msvc` and that the required MSVC build tools
are installed. CI is configured separately to use `link.exe` in an initialized
MSVC environment.

### DCS-BIOS Not Receiving Data

**Symptom:** Core shows no telemetry updates

**Checklist:**
1. Is DCS-BIOS installed correctly?
2. Is `Export.lua` loading the BIOS script?
3. Is firewall blocking UDP multicast?
4. Try: `netstat -an | findstr 5010`

### Check the supervised Rio connection

1. Check Core's HTTP listener with `curl http://127.0.0.1:7201/health`.
   Substitute the configured host and `CORE_HTTP_PORT` if needed. A response
   confirms HTTP reachability only.
2. In Integration's Dashboard, check Rio's status. If stopped, choose **Start**
   under Rio. If launch fails, check that the `kiki-rio` executable is installed
   beside Integration or built in the workspace's `kiki-rio` directory.
   **Ready for PTT** indicates voice readiness.
3. In Windows Task Manager, enable the **Command line** column under
   **Details**. The supervised `kiki-rio.exe` has `--integration-supervised-relay`
   and `-listen 127.0.0.1:0` (an automatically assigned port).
   Changing `CORE_WS_URL` in Rio cannot repair this path.
4. To confirm [DCS Core relay](ipc/rio-voice-v4.md#dcs-core-relay) publication
   in a protocol trace, match Integration's `core_relay_publish_v2`
   request to a `core_relay_publish_reply` with the same `request_id` and
   `result: ok`. Rio can accept a publication before mission data is available.

### Direct Core WebSocket client gets “connection refused”

For a direct IPC client, check that the target runtime is listening on
`CORE_WS_PORT` (default `7200`), that the client's URL matches the listener
and that the firewall permits the connection. The [isolated IPC smoke](#1-check-ipc-connection)
selects its own ports and tests a direct peer independently of the relay.

### Overlay/Desktop Not Visible

**Symptom:** Desktop window doesn't appear or is behind other windows

Left-click the Kiki tray icon to toggle window visibility. On Windows,
right-click the icon and choose **Show Integration window** to bring the
window forward. If the icon is unavailable, launch `kiki-integration.exe`
again to restore the running instance. See [Windows desktop roles](#windows-desktop-roles).

> **WSL note:** On WSL, the system tray is typically non-functional (D-Bus socket unavailable). The launcher detects WSL and automatically shows the window instead of relying on the tray.

### Windows shutdown incomplete or failed

If Integration is still running after Quit, check its shutdown status.
While cleanup is in progress, the same worker keeps its resources and continues
in the background. Wait for confirmed retirement. Choosing Quit again leaves
that worker in charge. A closed settings view or silent audio is not a cleanup receipt.

If Integration reports a shutdown failure, retain the running instance and
collect its logs before recovery. Restore unavailable hardware or services and
inspect the reported failure; another Quit does not reset failed Integration
cleanup or release its ownership. Do not launch a competing runtime or remove
its protected identity while it retains resources. A forced process termination
is outside graceful cleanup and does not prove resource retirement.

### Linux Troubleshooting

**Symptom:** PTT/Keyboard capture not working

**Fix:** Ensure your user is in the `input` group:
```bash
sudo usermod -aG input $USER
# Log out and back in for changes to take effect
```

**Symptom:** Audio issues (ALSA/cpal)

**Fix:** Ensure `libasound2-dev` is installed:
```bash
sudo apt install libasound2-dev pkg-config
```

---

## Development

### Remote Mac client

Use the [remote client guide](ipc/remote-client.md#run-v4-on-one-mac) for a
standalone Mac loopback listener, paired LAN access and explicit Start/PTT/End.
It records Mac and physical iOS qualification limits.
On macOS the default local target checks
for a verified managed Rio. Use **Run General Rio** to start an app-owned service
or choose a configured Rio Host.

### Running Tests

During editing, run the checks closest to the change from the repository root.
Run `npm run validate:local` before pushing.

Local validation builds the Desktop product bundle before the Rust checks.
It keeps the existing `desktop/dist` files when the output paths and bytes
match, so repeated validation preserves Cargo's existing Desktop build.
The local validation command holds the bundle lock through the workspace Rust
checks. Avoid running a separate Desktop build in the same checkout until
those checks finish.

| Change | Focused check | When to widen coverage |
| --- | --- | --- |
| Rust module | `cargo test --locked -p kiki-api stream::tests` (substitute the owning package and filter) | Run the workspace suite for shared behavior, features, or dependency changes. Run the Windows product role check for Desktop startup and role changes. |
| Desktop UI | `npm --prefix desktop test -- src/__tests__/SettingsPresentation.test.tsx` (substitute the affected file) | Run the full Desktop tests and `npm --prefix desktop run build` for changes that cross views or affect the production bundle. |
| Rio | Run `go test ./...` in `kiki-rio/`. | Run `npm run test:shared-fixtures` for shared fixtures and IPC peer changes. |
| Docs or CI policy | `npm run validate:docs` or `npm run test:qualification` | Run the affected platform or workflow when selection, inputs, or artifact handling changes. |

The root fixture suite exercises serialization tooling and the runtime IPC peer. On macOS, the local and protected v4 journeys exercise Go Rio with the Rust Frontend worker.

Cargo's development profile uses debug level 1 and optimization level 0.
Tests inherit those defaults. To enable full debug symbols for the current
PowerShell session, set both profile overrides before running Cargo:

```powershell
$env:CARGO_PROFILE_DEV_DEBUG = '2'
$env:CARGO_PROFILE_TEST_DEBUG = '2'
```

Clear both overrides with
`Remove-Item Env:CARGO_PROFILE_DEV_DEBUG, Env:CARGO_PROFILE_TEST_DEBUG`
to return to the workspace defaults.

Windows supports both workspace tests and full local validation:

```sh
# Rust tests across the workspace
cargo test --locked --workspace --verbose

# Full local validation before pushing
npm run validate:local
```

To check that concurrent Windows test processes use separate VR shared-memory
mappings, install [cargo-nextest](https://nexte.st/docs/installation/pre-built-binaries/)
and run the compositor's shared-memory unit and producer/consumer integration
tests from the repository root. This optional check runs each test in its own
process, so fixtures with colliding mapping names can interfere with each other.

```powershell
cargo nextest run --locked -p kiki-vr-compositor -E 'test(shmem::tests::) | test(producer_consumer_roundtrip::)' --no-fail-fast
```

For an intermittent Rust fixture failure, use
`cargo test --locked -p <package> --lib --no-run` to locate the test executable.
Run that same executable from the package directory with and without the test
name filter. Preserve the DLL search path from Cargo's test invocation for
fixtures that relaunch a copy of the executable. Record the build features,
`RUST_TEST_THREADS`, concurrent builds,
and test results including ignored cases. Use the first assertion and the
fixture's endpoint, process, and lifecycle observations to locate the failure.
Windows direct voice fixtures supply their own recognition backend and drive
PTT through test events. The native model and gamepad are unnecessary for
those focused cases.
For the HTTP handoff fixture, a rebind failure records the Windows TCP state
and owning PID for the fixture endpoints and wildcard binds to the server port.
This happens after the server has joined and the client has observed EOF and
closed.

Each run writes a `report.json` under `validation-timings/<run-id>/` in Cargo's
effective target directory, including when `CARGO_TARGET_DIR` is set. The
report records elapsed time and status for completed stages and the stage that
stopped validation. It links to that run's Cargo HTML reports and observed
linker invocations. Set `KIKI_VALIDATION_TIMINGS=0` to run the same validation
commands without timing collection. See [ordinary validation timings](ci/pipeline-architecture.md#ordinary-validation-timings)
for comparing local results with GitHub Actions.

The package exclusions in Windows CI apply only to that hosted job. Required
Linux CI runs the portable cohort, including full core tests and doctests.
Windows runs the full normal-default core suite separately from its other
workspace tests, including doctests, alongside its native responsibilities.
These selections do not restrict local common or platform-dependent tests.
Keep the comprehensive local commands above;
[CI responsibility and selection](ci/pipeline-architecture.md#job-topology)
describes the hosted split.

For the separate product check on Windows, follow the
[Desktop role check](../crates/kiki-desktop/src/README.md#native-test-diagnostics).

Automated DCS/VAICOM fixtures use retained test-owned loopback endpoints;
DCS and VoiceAttack may remain running during local validation. Rio IPC chain
and regression assertions use separate test-owned Rust Core subprocesses;
installed Core reachability never enables live mode automatically. Independent
fixture instances can run concurrently. See the
[runtime test guide](../crates/kiki-runtime/tests/README.md#parked-f-14b-taxi-command-bench)
for the isolated command bench and controlled port-occupancy qualification.
For communication commands, follow the
[offline verification policy](../CONTRIBUTING.md#communication-command-verification).
The [VAICOM live-test tool](tools/vaicom-live-test.md) is available for optional
troubleshooting.

Run these commands from the repository root:

```bash
# Rust tests across the workspace (cross-platform)
cargo test --locked --workspace

# Windows: kiki-core only, with or without -Filter
powershell -ExecutionPolicy Bypass -File scripts/run-tests.ps1

# Shared fixture and IPC tests
npm run test:shared-fixtures

# Apple Silicon offline native-client integration (builds test peers)
npm run test:v3-offline-local

# Protected loopback with ephemeral pairing and synthetic media
npm run test:v3-offline-protected

# Documentation checks, including Mermaid validator unit tests and rendering
npm run validate:docs

# Desktop unit tests and frontend production build (includes type checking)
npm --prefix desktop test
npm --prefix desktop run build

# Codegen regression tests: import injection, version owners and private staging
npm run test:codegen

# Fresh binding checks (generate, normalize and compare in private staging)
npm run validate:tsrs
npm run generate:contracts -- --check

# Explicitly publish normalized generated artifacts after source changes
npm run generate:tsrs
npm run generate:contracts
```

Both `validate:local` and `validate:macos-preparation` include the desktop
frontend build. CI runs the same deterministic Mermaid unit suite and desktop
build as required checks; documentation conformance and coverage remain
advisory. The frontend bundle does not qualify native Tauri packaging. See the
[CI architecture](ci/pipeline-architecture.md) for job and contract-check ownership.

### Protected Frontend file-audio handoff on Windows

From the repository root, run the two-Frontend test with the Windows build
prerequisites above and Go on `PATH`. Materialize Git LFS assets in a fresh
worktree before building the Rust test binary.

```powershell
node scripts/frontend-file-audio.mjs
```

The runner starts actual Go Rio on a TCP loopback port with the deterministic
provider. Two Frontend worker processes use separate test settings, routing
identities, and protected pairing stores. A fresh run enrolls both through
normal registration using invitations passed over private process pipes. The
second pass restarts all three processes and checks that both saved
installations reconnect. To rerun against those credentials later, pass
`--profile <directory>` with the parent of the printed evidence directory.

Each pass uses generated mono 24 kHz PCM WAV files in the `A` and `B` profile
directories. It checks the committed input hash at Rio and the deterministic
response at the selected client's file sink. A → B → A uses one General
conversation. Each observer attempts PTT and must see zero new capture and
playback. While B owns voice, the runner temporarily makes A's input WAV
unavailable. A must fail local preparation before requesting selection and B
must still complete its turn. The runner restores the WAV before retrying A.

The printed `run-*` directory holds the build logs and a `pass-*.jsonl` event
trace for each pass. Each client writes a separate `run-*-<pass>.pcm` file in
its profile directory, using signed 16-bit little-endian mono PCM at 24 kHz.
On failure, the runner reports the last observed Frontend stages. Check the
trace for device preparation, queued selection, Rio's decision, applied roles,
and the playback completion report. The runner shuts down its children and
checks that the listener has closed. All state is below the worktree's
`.ephemeral` directory. The test uses synthetic audio and measures file-sink
delivery. Physical audio routing requires its usual platform check.

### Record a problem

With a conversational model and a writable [Primary repository](../kiki-rio/README.md#read-only-markdown-sources),
ask Rio, “Record that the panel went blank.” Rio saves the observation
locally. Ask explicitly to synchronize if you want to transfer the commit.
If Rio cannot save, check the model and Primary before trying again.

On a development PC, clone the configured repository or pull its branch
after synchronization. Look for `category: feedback` in the committed
Markdown. A local change stays on the Rio host until transferred.
See [problem recording](specs/feedback.md) for intent and recovery.

### Private Markdown summaries

Use a protected, paired connection that offers `session-private-model/1`.
Select the OpenAI route on Rio for private model tasks. The committed page
must fit within **12,000 UTF-8 bytes**. Save and commit edits before granting
access to the new snapshot.

Open **Private Markdown summary** in the native Frontend conversation after
connecting to a paired Rio on Windows or macOS. Enter a source name, the absolute
path to a local checkout with its own `.git` directory, its local branch, and one
repository-relative `.md` or `.markdown` path. The application's PATH must
include Git 2.45 or newer, or a Git build with `--no-lazy-fetch` support.
**Grant read access** reads the committed UTF-8 file and rejects NUL bytes.
**Summarize with Rio**
sends the committed snapshot to the configured provider through Rio's
[session-private model feature](ipc/rio-voice-v4.md#session-private-model-tasks).
The summary appears in the inspector for that attachment and conversation.

Update the local branch outside Kiki, then choose **Refresh snapshot** to read
its new commit. The inspector labels a summary as from an earlier snapshot when
the selected file changes. An unrelated commit preserves summary freshness.
Refresh by itself performs no model call. **Revoke access** immediately removes
the snapshot and result from the inspector and confirms cancellation with Rio
when a task is pending. The checkout and the public conversation keep their
existing state.

For the Windows transport test, build the [native test worker](#protected-frontend-file-audio-handoff-on-windows),
set `KIKI_TEST_PRIVATE_TASK_FRONTEND` to its absolute executable path, and run
the following from `kiki-rio/`. The fixture uses a synthetic Git repository, an
inert model, and the software audio sink.

```powershell
go test -mod=readonly ./internal/voice -run '^Test(NativeSessionPrivateTaskDuringPublicPlayback|SessionPrivateTask)' -count=1
```

### Shared state fixtures

Standalone contract validation generates the Rust fixture at
`contracts/fixtures/unified-state-full.json`. During `validate:local`, contract
validation reuses the private fixture from the workspace test. CI downloads the
current-run Rust artifact and uses artifact mode. The strict consumer requires both the payload
and its provenance and compares the independently selected
`KIKI_FIXTURE_EXPECTED_CHECKOUT`, repository,
run/attempt, Linux producer configuration, schema hashes and payload hash. Missing
or mismatched provenance fails before parsing and never invokes Cargo. See the
[contract registry](../contracts/README.md#generated-verification-artifacts)
for the artifact transfer and retention rules.

See the [Testing Guideline](guidelines/testing-guideline.md) for test design,
responsibilities, and Rust test placement.

### Preparing a Windows coverage comparison

For an explicitly released same-revision coverage comparison, use the
[Windows evidence wrapper](../scripts/run-windows-native-evidence.ps1) from a
prepared Windows checkout. Supply `-Mode compare`, a fresh absolute
`-OutputDirectory` with an existing parent, and the independently selected full
`-ExpectedCheckout` SHA. `-Mode products` collects the separate normal dev
build/frontend/startup evidence. The exact commands and fixed source/feature
expectations live in the [collector](../scripts/windows-native-comparison.mjs)
and [native selection](../scripts/windows-native-selection.json).

These operations require the hosted native prerequisites, submodule/LFS assets
and private job data used by CI; they do not authorize a hosted run or retire
the broad baseline. Keep default-product receipts before a later stripped IPC
build overwrites the same binary path. Verify the wrapper containment receipt
as well as collection reports, and retain failed-attempt diagnostics. The
[CI comparison guide](ci/pipeline-architecture.md#windows-coverage-comparison-collection)
defines proof limits and the separate Linux replacement gate.

### Validating Contracts

```bash
npm run validate:contracts
```

### Contributing: VR Shared-Memory Protocol Verification

When your branch touches the VR compositor, OpenXR reader, checked-in protocol header, or desktop
VR health contract, run this focused verification set from the repo root.

```powershell
# Rust producer and consumer behavior
cargo test --locked -p kiki-vr-compositor --lib --tests
cargo test --locked -p kiki-vr --lib --tests

# Rust lint for the touched VR crates
cargo clippy --locked -p kiki-vr-compositor -p kiki-vr --all-targets -- -D warnings

# Desktop and contract surfaces touched by VR health reporting
npm run lint:desktop
npm run typecheck:desktop
npm run validate:contracts

# OpenXR consumer smoke test for the checked-in C ABI and snapshot reader
./scripts/run-openxr-smoke.ps1
# Verify active checks in the actual Release binary (also run by ordinary CI):
powershell -NoProfile -File scripts/openxr-smoke.windows.test.ps1 -BinaryOnly
# After wrapper, CI invocation, CMake/test-discovery or failure-handling changes,
# also qualify configure/build failure propagation and empty CTest selection:
powershell -NoProfile -File scripts/openxr-smoke.windows.test.ps1
```

CI follow-through for the Protocol v4 rollout should mirror this same set rather than introduce a
separate VR-only checklist.

### Project Structure

This tree highlights common starting points for running and testing Kiki.
Use the [module map](../MAP.md#major-modules) to find component guides and
the [architecture overview](arch/overview.md#system-overview) to see how the
components work together. The [workspace manifest](../Cargo.toml) lists all
Rust workspace members.

```text
kiki/
├── crates/
│   ├── kiki-core/              # Domain logic, rules and intent catalog
│   ├── kiki-dcs/               # DCS-BIOS, DCS Lua and VAICOM adapters
│   ├── kiki-speech/            # Speech recognition and grammars
│   ├── kiki-api/               # HTTP and server-sent events
│   ├── kiki-runtime/           # Audio, PTT, bridge and settings services
│   ├── kiki-desktop/           # Tauri entry points for Frontend and Integration
│   ├── kiki-desktop-app/       # Shared desktop application assembly
│   ├── kiki-desktop-contracts/ # Rust types for TypeScript bindings
│   ├── kiki-headless/          # Headless binary (full runtime without Tauri)
│   ├── kiki-vr/                # VR overlay runtime bridge (Windows)
│   ├── kiki-vr-compositor/     # VR atlas rendering and shared-memory producer
│   ├── kiki-cli/               # Runtime-backed command line
│   └── kiki-tools/             # VAICOM and DCS operational CLIs
├── desktop/            # Tauri frontend and build config
├── kiki-rio/           # Go service for conversation, Training and provider sessions
├── contracts/          # Shared contracts and JSON schemas
├── scripts/            # Build and run scripts
├── tests/              # Integration tests and scenarios
├── test-data/          # Test fixtures
└── docs/               # Documentation
```

---

## Next Steps

- Read the [Architecture Overview](arch/overview.md) doc for system design details
- Check [Comms & Checklists](specs/comms-intents.md) for intent specifications
- See [Roadmap](roadmap/README.md) for upcoming features
