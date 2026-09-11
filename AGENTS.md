# AGENTS

## What this repo is
Kiki is a Naval Aviation Voice Companion for DCS World (F-14 Tomcat). The workspace combines a Rust core/runtime, a Tauri desktop app, a headless runtime, a Node/TypeScript Rio service, and VR overlay components. Root docs stay navigational, with two exceptions that own their subject: `CONTRIBUTING.md` owns repository rules and declarations, and `WORKFLOW.md` owns the contribution flow. Other durable truth lives in `contracts/` and the canonical buckets under `docs/`.

## Golden Path
1. **Telemetry ingestion**: DCS-BIOS exports cockpit state over UDP multicast to the Core runtime. See [docs/arch/overview.md](docs/arch/overview.md).
2. **Voice capture and recognition**: local speech handling and optional agent-side voice services feed recognition and dispatch. See [docs/ipc/desktop-rio-audio.md](docs/ipc/desktop-rio-audio.md) and [docs/arch/rio-boundary.md](docs/arch/rio-boundary.md).
3. **Contract-defined IPC**: Rio sends `tool_request` payloads to the Core over the canonical interfaces in [docs/ipc/core-rio.md](docs/ipc/core-rio.md) and [contracts/](contracts/).
4. **Intent execution and state updates**: the Core applies rules, executes actions, updates unified state, and emits overlay or UX events. See [docs/arch/overview.md](docs/arch/overview.md) and [contracts/unified-state.schema.json](contracts/unified-state.schema.json).
5. **Pilot feedback**: desktop UI and Windows VR overlay consumers render results and health feedback. See [docs/ipc/vr-overlay-shmem.md](docs/ipc/vr-overlay-shmem.md) and [desktop/README.md](desktop/README.md).

## How to run
- Start with [docs/getting-started.md](docs/getting-started.md) for setup, run modes, verification, and troubleshooting.
- GUI + Core runtime: [docs/getting-started.md#running-the-system](docs/getting-started.md#running-the-system)
- Headless workflows: [docs/getting-started.md#running-the-system](docs/getting-started.md#running-the-system)
- Common environment variables: `CORE_BIND_ADDR` (IPv4 only), `CORE_WS_PORT`, `CORE_AUDIO_WS_PORT`, `CORE_ENABLE_CAPABILITY_STREAM`, `KIKI_DATA_DIR`, `KIKI_DEV`, `KIKI_IPC_TOKEN` — see [docs/getting-started.md#environment-variables](docs/getting-started.md#environment-variables) and `kiki config list` for the full set.

## How to test
- `npm run validate:docs` for documentation-only changes; this runs markdown lint, Mermaid validation, doc path validation, and doc port validation.
- `npm run validate:macos-preparation` for the offline macOS provider/simulation path; includes the authenticated two-process scenarios and disables native audio/gamepad/Vosk features in Rust checks. Default-feature Windows/device qualification remains separate.
- `npm run validate:local` for routine deterministic local validation before pushing; this includes docs, formatting, linting, Rust, desktop IPC boundary, Rio contract/codegen, intent contract, desktop, and Rio checks, while excluding environment-heavy smoke, e2e, audit, and live-system workflows.
- `powershell scripts/run-ipc-smoke.ps1` for IPC smoke validation.
- `npm run validate:contracts` in `rio/` for focused contract validation when iterating in Rio.
- `npm run test:codegen:tsrs-imports` for focused ts-rs generated-types import injector tests.
- `npm test` in `rio/` for focused Rio tests.
- `npm test` in `desktop/` for focused desktop unit tests.
- `node scripts/validate-doc-paths.mjs` and `node scripts/validate-doc-ports.mjs` remain available for targeted doc path or port checks.

## Contributing
- See [CONTRIBUTING.md](CONTRIBUTING.md) for commit policy, pull request policy, and shared hook usage.
- See [WORKFLOW.md](WORKFLOW.md) for step-by-step contribution workflow (picking work, creating issues, opening PRs, post-merge).
- See [Code Review Guideline](docs/guidelines/code-review-guideline.md) for review priorities (P0–P3), with domain-specific checks in [review-rust.md](docs/guidelines/review-rust.md), [review-typescript.md](docs/guidelines/review-typescript.md), [review-domain.md](docs/guidelines/review-domain.md), and [dependency-audit-guideline.md](docs/guidelines/dependency-audit-guideline.md).
- This repository uses shared hooks from `scripts/hooks`; `npm install` configures them automatically via the `prepare` script.
- If you already use a custom `core.hooksPath`, merge these hooks into that setup instead of overwriting it blindly.
- Optional convenience: `git config commit.template .gitmessage.txt`.

## Decision Matrix

### Do without asking
- Fix typos, formatting, and lint violations
- Add or update tests for code you changed
- Update docs that your change makes stale
- Create or update tech-debt entries in `docs/tech-debt/`
- Create follow-up issues from review or implementation findings
- Run the full local validation suite before pushing

### Ask first
- Change a contract schema or cross-module interface
- Add a new dependency (crate or npm package)
- Move, rename, or delete existing files
- Modify CI pipeline or hook behavior
- Create a new roadmap item or decision record *(Reviewed: documentation checklist, Documentation Impact Gate)*
- Change the scope of an existing issue mid-implementation

### Do not do
- Push directly to `main`
- Merge your own PR without review
- Skip pre-commit hooks (`--no-verify`)
- Commit secrets, credentials, or API keys
- Expand PR scope beyond the linked issue
- Duplicate information that belongs in an existing canonical doc

## Documentation Rules
- `AGENTS.md` is the agent entry point; `MAP.md` is the canonical “where is X?” index.
- `contracts/` is authoritative for cross-module interfaces; `docs/ipc/` explains sequences and examples.
- `docs/arch/` owns system shape, `docs/adr/` owns durable decisions, and `docs/tech-debt/` owns known structural debt.
- `docs/harness/` documents external orchestration assumptions; do not store live plan state in repo docs.
- New durable docs should land by scope in `docs/arch/`, `docs/specs/`, `docs/adr/`, `docs/roadmap/`, module docs, `docs/knowledge/`, `docs/harness/`, `docs/tools/`, or `docs/ci/` based on ownership. Update [docs/roadmap/README.md](docs/roadmap/README.md) when roadmap item status changes.
- Update `MAP.md` in the same PR when docs or code paths move.

## Where to find things
- `docs/arch/` — system architecture, runtime topology, invariants
- `docs/adr/` — decision records for cross-module or long-lived choices
- `docs/ipc/` — protocol narratives and message sequences
- `contracts/` — authoritative schemas and shared data files
- `docs/specs/` — domain behavior and intent specifications
- `docs/knowledge/` — Kiki-authored integration knowledge about external systems we do not own
- `docs/roadmap/` — roadmap direction and target outcomes
- `docs/tech-debt/` — active structural debt register
- `docs/harness/` — external harness boundary and assumptions
- `docs/tools/` — operator guides for the command-line tools this repository ships
- `docs/ci/` — CI pipeline architecture and operating notes
- `docs/guidelines/` — documentation and engineering rules
- `docs/knowledge/references/` — copied upstream or vendor reference material, not Kiki-owned truth
- `crates/*/src/README.md` and `architecture.md` — module-local entry points

## Index
- [WORKFLOW.md](WORKFLOW.md)
- [CONTRIBUTING.md](CONTRIBUTING.md)
- [MAP.md](MAP.md)
- [docs/getting-started.md](docs/getting-started.md)
- [docs/arch/overview.md](docs/arch/overview.md)
- [docs/knowledge/README.md](docs/knowledge/README.md)
- [docs/ipc/core-rio.md](docs/ipc/core-rio.md)
- [crates/kiki-dcs/src/vaicom/README.md](crates/kiki-dcs/src/vaicom/README.md)
- [docs/guidelines/documentation-standard.md](docs/guidelines/documentation-standard.md)
- [docs/guidelines/project-management-model.md](docs/guidelines/project-management-model.md)
- [docs/guidelines/documentation-checklists.md](docs/guidelines/documentation-checklists.md)
- [docs/guidelines/decision-record-template.md](docs/guidelines/decision-record-template.md)
- [docs/guidelines/module-doc-template.md](docs/guidelines/module-doc-template.md)
- [docs/guidelines/roadmap-item-template.md](docs/guidelines/roadmap-item-template.md)
- [docs/guidelines/tech-debt-template.md](docs/guidelines/tech-debt-template.md)
- [docs/guidelines/pr-guideline.md](docs/guidelines/pr-guideline.md)
- [docs/guidelines/code-review-guideline.md](docs/guidelines/code-review-guideline.md)
- [docs/guidelines/dependency-audit-guideline.md](docs/guidelines/dependency-audit-guideline.md)
- [docs/guidelines/review-rust.md](docs/guidelines/review-rust.md)
- [docs/guidelines/review-typescript.md](docs/guidelines/review-typescript.md)
- [docs/guidelines/review-domain.md](docs/guidelines/review-domain.md)
- [docs/guidelines/error-handling.md](docs/guidelines/error-handling.md)
- [docs/guidelines/initial-gardening-guide.md](docs/guidelines/initial-gardening-guide.md)
- [docs/harness/external-harness-boundary.md](docs/harness/external-harness-boundary.md)
