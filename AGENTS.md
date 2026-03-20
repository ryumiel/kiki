# AGENTS

## What this repo is
Kiki is a Naval Aviation Voice Companion for DCS World (F-14 Tomcat). The workspace combines a Rust core/runtime, a Tauri desktop app, a headless runtime, a Node/TypeScript agent service, and VR overlay components. Root docs stay navigational; durable truth lives in `contracts/` and the canonical buckets under `docs/`.

## Golden Path
1. **Telemetry ingestion**: DCS-BIOS exports cockpit state over UDP multicast to the Core runtime. See [docs/arch/overview.md](docs/arch/overview.md).
2. **Voice capture and recognition**: local speech handling and optional agent-side voice services feed recognition and dispatch. See [docs/ipc/desktop-agent-audio.md](docs/ipc/desktop-agent-audio.md) and [docs/arch/agent-service-boundary.md](docs/arch/agent-service-boundary.md).
3. **Contract-defined IPC**: the Agent Service sends `tool_request` payloads to the Core over the canonical interfaces in [docs/ipc/core-agent.md](docs/ipc/core-agent.md) and [contracts/](contracts/).
4. **Intent execution and state updates**: the Core applies rules, executes actions, updates unified state, and emits overlay or UX events. See [docs/arch/overview.md](docs/arch/overview.md) and [contracts/unified-state.schema.json](contracts/unified-state.schema.json).
5. **Pilot feedback**: desktop UI and Windows VR overlay consumers render results and health feedback. See [docs/ipc/vr-overlay-shmem.md](docs/ipc/vr-overlay-shmem.md) and [desktop/README.md](desktop/README.md).

## How to run
- Start with [docs/getting-started.md](docs/getting-started.md) for setup, run modes, verification, and troubleshooting.
- GUI + Core runtime: [docs/getting-started.md#running-the-system](docs/getting-started.md#running-the-system)
- Headless workflows: [docs/getting-started.md#running-the-system](docs/getting-started.md#running-the-system)
- Common environment variables: `CORE_BIND_ADDR`, `KIKI_DATA_DIR`, `KIKI_DEV`, `KIKI_IPC_TOKEN`

## How to test
- `cargo fmt --all --check`
- `cargo test --workspace`
- `cargo clippy --workspace --all-targets -- -D warnings`
- `npm run lint:markdown`
- `npm run format:web:check`
- `npm run lint:web`
- `npm test` in `rio/`
- `npm run validate:contracts` in `rio/`
- `powershell scripts/run-ipc-smoke.ps1`
- `node scripts/validate-doc-paths.mjs` and `node scripts/validate-doc-ports.mjs` when docs, file paths, or ports change

## Contributing
- See [CONTRIBUTING.md](CONTRIBUTING.md) for commit policy, pull request policy, and shared hook usage.
- This repository uses shared hooks from `scripts/hooks`; `npm install` configures them automatically via the `prepare` script.
- If you already use a custom `core.hooksPath`, merge these hooks into that setup instead of overwriting it blindly.
- Optional convenience: `git config commit.template .gitmessage.txt`.

## Documentation Rules
- `AGENTS.md` is the agent entry point; `MAP.md` is the canonical “where is X?” index.
- `contracts/` is authoritative for cross-module interfaces; `docs/ipc/` explains sequences and examples.
- `docs/arch/` owns system shape, `docs/adr/` owns durable decisions, and `docs/tech-debt/` owns known structural debt.
- `docs/harness/` documents external orchestration assumptions; do not store live plan state in repo docs.
- New durable docs should land by scope in `docs/arch/`, `docs/specs/`, `docs/adr/`, `docs/roadmap/`, module docs, `docs/knowledge/`, or `docs/harness/` based on ownership. Update [docs/roadmap/README.md](docs/roadmap/README.md) when roadmap item status changes.
- Update `MAP.md` in the same PR when docs or code paths move.

## Where to find things
- `docs/arch/` — system architecture, runtime topology, invariants
- `docs/adr/` — accepted architecture and design decisions
- `docs/ipc/` — protocol narratives and message sequences
- `contracts/` — authoritative schemas and shared data files
- `docs/specs/` — domain behavior and intent specifications
- `docs/knowledge/` — Kiki-authored integration knowledge about external systems we do not own
- `docs/roadmap/` — roadmap direction and target outcomes
- `docs/tech-debt/` — active structural debt register
- `docs/harness/` — external harness boundary and assumptions
- `docs/guidelines/` — documentation and engineering rules
- `docs/references/` — external and vendor reference material
- `crates/*/src/README.md` and `architecture.md` — module-local entry points

## Index
- [CONTRIBUTING.md](CONTRIBUTING.md)
- [MAP.md](MAP.md)
- [docs/getting-started.md](docs/getting-started.md)
- [docs/arch/overview.md](docs/arch/overview.md)
- [docs/knowledge/README.md](docs/knowledge/README.md)
- [docs/ipc/core-agent.md](docs/ipc/core-agent.md)
- [crates/kiki-dcs/src/vaicom/README.md](crates/kiki-dcs/src/vaicom/README.md)
- [docs/guidelines/documentation-standard.md](docs/guidelines/documentation-standard.md)
- [docs/guidelines/project-management-model.md](docs/guidelines/project-management-model.md)
- [docs/guidelines/documentation-checklists.md](docs/guidelines/documentation-checklists.md)
- [docs/guidelines/adr-template.md](docs/guidelines/adr-template.md)
- [docs/guidelines/module-doc-template.md](docs/guidelines/module-doc-template.md)
- [docs/guidelines/roadmap-item-template.md](docs/guidelines/roadmap-item-template.md)
- [docs/guidelines/tech-debt-template.md](docs/guidelines/tech-debt-template.md)
- [docs/guidelines/pr-guideline.md](docs/guidelines/pr-guideline.md)
- [docs/guidelines/code-review-guideline.md](docs/guidelines/code-review-guideline.md)
- [docs/guidelines/review-rust.md](docs/guidelines/review-rust.md)
- [docs/guidelines/review-typescript.md](docs/guidelines/review-typescript.md)
- [docs/guidelines/review-domain.md](docs/guidelines/review-domain.md)
- [docs/guidelines/initial-gardening-guide.md](docs/guidelines/initial-gardening-guide.md)
- [docs/harness/external-harness-boundary.md](docs/harness/external-harness-boundary.md)
