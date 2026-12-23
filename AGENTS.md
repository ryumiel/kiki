# AGENTS

## What this repo is
Kiki explores context-aware voice interaction using DCS World (F-14 Tomcat) and Windows OpenXR as its current test environments. The workspace combines a Rust core/runtime, a Tauri desktop app, a headless runtime, a Go Rio service, and VR overlay components. Root docs stay navigational, with two exceptions that own their subject: `CONTRIBUTING.md` owns repository rules and declarations, and `WORKFLOW.md` owns the contribution flow. Other durable truth lives in `contracts/` and the canonical buckets under `docs/`.

## Read for your task
Load the guidance relevant to the work you are doing; these links are not a mandatory reading sequence.

- To locate code or documentation, use [MAP.md](MAP.md).
- For contribution policies, commits, or PR requirements, read [CONTRIBUTING.md](CONTRIBUTING.md).
- When choosing work, managing an issue, or opening or merging a PR, use [WORKFLOW.md](WORKFLOW.md).
- Before merging after `main` advances, follow the [per-check evidence procedure](WORKFLOW.md#assessing-evidence-after-a-base-advance).
- When creating or changing documentation, consult the relevant sections of the [documentation standard](docs/guidelines/documentation-standard.md) and [documentation checklists](docs/guidelines/documentation-checklists.md).
- For setup or local execution, use [getting started](docs/getting-started.md).

## Golden Path
1. **Telemetry ingestion**: DCS-BIOS exports cockpit state over UDP multicast to the Core runtime. See [docs/arch/overview.md](docs/arch/overview.md).
2. **Voice capture and recognition**: local speech handling and optional agent-side voice services feed recognition and dispatch. See [docs/ipc/desktop-rio-audio.md](docs/ipc/desktop-rio-audio.md) and [docs/arch/rio-boundary.md](docs/arch/rio-boundary.md).
3. **DCS tool calls**: Rio sends `core_relay_invoke` over Voice v4 to Integration, which uses its verified Core attachment. Direct Core clients can use the local HTTP and WebSocket interfaces. See [Core–Rio IPC](docs/ipc/core-rio.md#local-core-tool-discovery-and-invocation).
4. **Intent execution and state updates**: the Core applies rules, executes actions, updates unified state, and emits overlay or UX events. See [docs/arch/overview.md](docs/arch/overview.md) and [contracts/unified-state.schema.json](contracts/unified-state.schema.json).
5. **Pilot feedback**: desktop UI and Windows VR overlay consumers render results and health feedback. See [docs/ipc/vr-overlay-shmem.md](docs/ipc/vr-overlay-shmem.md) and [desktop/README.md](desktop/README.md).

## How to run
- Before launching Integration on Windows for the first time, follow the [Windows desktop setup](docs/getting-started.md#windows-desktop-roles) to initialize its identity. If a matching identity is pending, finish it while Integration is stopped.
- GUI: `npm exec --prefix desktop -- tauri dev`; Core CLI: `cargo run --bin kiki-cli`; headless runtime: `cargo run --bin kiki-headless`; start Rio separately with `cd kiki-rio && go run ./cmd/kiki-rio -provider deterministic`. See [getting started](docs/getting-started.md#running-the-system).

## How to test

- For ordinary Windows/Linux CI build profiles, output reuse and cache behavior, see [CI architecture](docs/ci/pipeline-architecture.md#hosted-compiler-cache).
- For declared Node/npm baseline checks, run `npm run validate:toolchain`; aggregate validation runs it first.
- For documentation work, run `npm run validate:docs`.
- For portable qualification controller checks, run `npm run test:qualification`. For routine cache policy changes, run `npm run test:compiler-cache`.
- For explicitly requested heavy platform/RC qualification, follow the [CI activation procedure](docs/ci/pipeline-architecture.md#apple-qualification-workload).
- For communication command verification policy, see [CONTRIBUTING.md](CONTRIBUTING.md#communication-command-verification).
- For collection-only Linux preparation, follow the [manual collection guide](docs/ci/pipeline-architecture.md#portable-linux-preparation-tools).
- For full local validation before pushing, run `npm run validate:local`; for offline macOS preparation, use `npm run validate:macos-preparation` as described in [the macOS guide](docs/getting-started.md#offline-macos-preparation).
- Focused module commands are listed in [getting started](docs/getting-started.md#running-tests).

## Debugging
- Debug connection problems with `curl http://127.0.0.1:7201/health`; see [troubleshooting](docs/getting-started.md#troubleshooting).
- If editing Core–Rio messages, read [Core–Rio IPC](docs/ipc/core-rio.md); if editing VR shared memory, read [the VR overlay IPC guide](docs/ipc/vr-overlay-shmem.md).

## Decision Matrix

### Do without asking
- Fix typos, formatting, and lint violations
- Add or update tests for code you changed
- Update docs that your change makes stale
- Add a suitable dependency for in-scope work under the [implementation and verification policy](CONTRIBUTING.md#implementation-and-verification)
- Create or update tech-debt entries in `docs/tech-debt/`
- Create follow-up issues from review or implementation findings
- Run the full local validation suite before pushing

### Ask first
- Change a contract schema or cross-module interface
- Move, rename, or delete existing files
- Modify CI pipeline or hook behavior
- Create a new roadmap item or decision record
- Change the scope of an existing issue mid-implementation

### Do not do
- Push directly to `main`
- Merge your own PR without review
- Skip pre-commit hooks (`--no-verify`)
- Commit secrets, credentials, or API keys
- Expand PR scope beyond the linked issue
- Duplicate information that belongs in an existing canonical doc
