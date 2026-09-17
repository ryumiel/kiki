# AGENTS

## What this repo is
Kiki is a Naval Aviation Voice Companion for DCS World (F-14 Tomcat). The workspace combines a Rust core/runtime, a Tauri desktop app, a headless runtime, a Node/TypeScript Rio service, and VR overlay components. Root docs stay navigational, with two exceptions that own their subject: `CONTRIBUTING.md` owns repository rules and declarations, and `WORKFLOW.md` owns the contribution flow. Other durable truth lives in `contracts/` and the canonical buckets under `docs/`.

## Read for your task
Load the guidance relevant to the work you are doing; these links are not a mandatory reading sequence.

- To locate code or documentation, use [MAP.md](MAP.md).
- For contribution policies, commits, or PR requirements, read [CONTRIBUTING.md](CONTRIBUTING.md).
- When choosing work, managing an issue, or opening or merging a PR, use [WORKFLOW.md](WORKFLOW.md).
- When creating or changing documentation, consult the relevant sections of the [documentation standard](docs/guidelines/documentation-standard.md) and [documentation checklists](docs/guidelines/documentation-checklists.md).
- For setup or local execution, use [getting started](docs/getting-started.md).

## Golden Path
1. **Telemetry ingestion**: DCS-BIOS exports cockpit state over UDP multicast to the Core runtime. See [docs/arch/overview.md](docs/arch/overview.md).
2. **Voice capture and recognition**: local speech handling and optional agent-side voice services feed recognition and dispatch. See [docs/ipc/desktop-rio-audio.md](docs/ipc/desktop-rio-audio.md) and [docs/arch/rio-boundary.md](docs/arch/rio-boundary.md).
3. **Contract-defined IPC**: Rio sends `tool_request` payloads to the Core over the canonical interfaces in [docs/ipc/core-rio.md](docs/ipc/core-rio.md) and [contracts/](contracts/).
4. **Intent execution and state updates**: the Core applies rules, executes actions, updates unified state, and emits overlay or UX events. See [docs/arch/overview.md](docs/arch/overview.md) and [contracts/unified-state.schema.json](contracts/unified-state.schema.json).
5. **Pilot feedback**: desktop UI and Windows VR overlay consumers render results and health feedback. See [docs/ipc/vr-overlay-shmem.md](docs/ipc/vr-overlay-shmem.md) and [desktop/README.md](desktop/README.md).

## How to run
- GUI: `cargo tauri dev`; Core CLI: `cargo run --bin kiki-cli`; headless runtime: `cargo run --bin kiki-headless`; start Rio separately with `cd rio && npm run dev`. See [getting started](docs/getting-started.md#running-the-system).

## How to test
- For documentation work, run `npm run validate:docs`.
- For full local validation before pushing, run `npm run validate:local`; for offline macOS preparation, use `npm run validate:macos-preparation` as described in [the macOS guide](docs/getting-started.md#offline-macos-preparation).
- Focused module commands are listed in [getting started](docs/getting-started.md#running-tests).

## Debugging
- Debug connection problems with `curl http://127.0.0.1:7201/health`; see [troubleshooting](docs/getting-started.md#troubleshooting).
- If editing Core–Rio messages, read [Core–Rio IPC](docs/ipc/core-rio.md); if editing VR shared memory, read [the VR overlay IPC guide](docs/ipc/vr-overlay-shmem.md).

## Decision Matrix

### Do without asking
- Fix typos, formatting, and lint violations *(Reviewed: documentation checklist "permission matrix")*
- Add or update tests for code you changed *(Reviewed: documentation checklist "permission matrix")*
- Update docs that your change makes stale *(Reviewed: documentation checklist "permission matrix")*
- Create or update tech-debt entries in `docs/tech-debt/` *(Reviewed: documentation checklist "permission matrix")*
- Create follow-up issues from review or implementation findings *(Reviewed: documentation checklist "permission matrix")*
- Run the full local validation suite before pushing *(Reviewed: documentation checklist "permission matrix")*

### Ask first
- Change a contract schema or cross-module interface *(Reviewed: documentation checklist "permission matrix")*
- Add a new dependency (crate or npm package) *(Reviewed: documentation checklist "permission matrix")*
- Move, rename, or delete existing files *(Reviewed: documentation checklist "permission matrix")*
- Modify CI pipeline or hook behavior *(Reviewed: documentation checklist "permission matrix")*
- Create a new roadmap item or decision record *(Reviewed: documentation checklist, Documentation Impact Gate)*
- Change the scope of an existing issue mid-implementation *(Reviewed: documentation checklist "permission matrix")*

### Do not do
- Push directly to `main` *(Reviewed: documentation checklist "permission matrix")*
- Merge your own PR without review *(Reviewed: documentation checklist "permission matrix")*
- Skip pre-commit hooks (`--no-verify`) *(Reviewed: documentation checklist "permission matrix")*
- Commit secrets, credentials, or API keys *(Reviewed: documentation checklist "permission matrix")*
- Expand PR scope beyond the linked issue *(Reviewed: documentation checklist "permission matrix")*
- Duplicate information that belongs in an existing canonical doc *(Reviewed: documentation checklist "permission matrix")*
