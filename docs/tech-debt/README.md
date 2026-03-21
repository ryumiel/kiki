# Tech Debt Register

This directory tracks structural debt that should survive individual tasks or PRs. Use it for accepted limitations, cleanup triggers, and architectural gaps that still matter after the current change is done.

## Active Items

| Item | Status | Affected areas | Summary |
|------|--------|----------------|---------|
| [Roadmap docs drifting into issue tracking](roadmap-doc-drift-into-issue-tracking.md) | Accepted debt | `docs/roadmap/`, guidelines | Roadmap docs can slowly pick up task-level progress and start competing with the external issue tracker. |
| [VR SHM multi-consumer gap](vr-shm-multi-consumer.md) | Accepted debt | `kiki-vr`, `kiki-vr-compositor`, `openxr-layer`, desktop preview | VR Preview and the OpenXR layer cannot reliably consume the same shared-memory stream at the same time. |
| [API layer WorldModel coupling](api-worldmodel-coupling.md) | Accepted debt | `kiki-api`, `kiki-dcs` | kiki-api imports DCS adapter internals for world-model reconciliation instead of consuming a trait-based interface. |
| [Code-driven rule engine](code-driven-rule-engine.md) | Accepted debt | `kiki-core` | RuleEngine uses hard-coded if statements; adding rules requires a code change and recompile. |
| [Audio callback panic safety](audio-callback-panic-safety.md) | Accepted debt | `kiki-runtime` | Audio callbacks have no `catch_unwind`; thread death goes silent with no detection. See doc for per-callback risk analysis. |
| [Elevated helper testability gap](elevated-helper-testability-gap.md) | Accepted debt | `crates/kiki-elevated-helper`, Windows install/restore path | The elevated helper cannot participate in normal non-elevated automated tests because the binary requires administrator launch and keeps its privileged logic in `main.rs`. |
| [Exact-match-only IPC version checking](no-ipc-version-negotiation.md) | Accepted debt | `contracts/`, `kiki-runtime`, `kiki-dcs`, `rio/` | WebSocket handshake checks exact version match but has no semantic versioning range or graceful degradation. |
| [Desktop Tauri error payload E2E gap](desktop-tauri-error-payload-e2e-gap.md) | Accepted debt | `crates/kiki-desktop`, `desktop/src/core`, Tauri IPC boundary | Structured desktop command errors do not yet have an end-to-end test proving rejected Tauri calls arrive in JS with `kind`, `code`, and `message`. |
| [Desktop CSS minify warning](desktop-css-minify-warning.md) | Accepted debt | `desktop/`, frontend build pipeline | `npm run build` succeeds but still emits an esbuild CSS minify warning, reducing confidence in clean frontend validation output. |
| [No Cargo release profiles](no-cargo-release-profiles.md) | Accepted debt | Root `Cargo.toml`, all crates | No LTO, no `codegen-units = 1`, no symbol stripping — release builds use unoptimized Cargo defaults. |
| [No React Error Boundaries](no-react-error-boundaries.md) | Accepted debt | `desktop/src/` | Any unhandled render error crashes the entire app to a white screen with no user feedback. |
| [Desktop frontend type generation gap](desktop-type-generation-gap.md) | Accepted debt | `desktop/src/core/coreApi.ts`, `contracts/` | Hand-written TypeScript interfaces can silently drift from the Rust structs and JSON schemas they mirror. |
| [No workspace dependency centralization](no-workspace-dependency-centralization.md) | Accepted debt | Root `Cargo.toml`, all crate manifests | Each crate pins dependency versions independently; no `[workspace.dependencies]` for shared version management. |
| [Desktop crate wide dependency surface](desktop-wide-dependency-surface.md) | Accepted debt | `crates/kiki-desktop/` | Desktop shell depends on 7 internal crates directly instead of only `kiki-runtime`. |
| [Manual contract code generation](manual-contract-generation.md) | Accepted debt | `scripts/generate-contracts.js`, `rio/`, `kiki-core` | Dual-language contract code generation must be run manually; stale generated code is possible. |
| [Rio bare catch blocks](rio-bare-catch-blocks.md) | Accepted debt | `rio/src/` (4 files, 5 sites) | Bare `catch {}` blocks discard error details; exceptions are logged without message or stack trace. |
| [IPC token file permissions race](ipc-token-file-permissions-race.md) | Accepted debt | `kiki-core` | Token file is briefly world-readable between write and chmod on Unix; atomic restricted-mode creation needs platform-specific APIs. |
| [WS handshake role enforcement](ws-handshake-role-enforcement.md) | Accepted debt | `kiki-runtime` | Core WS accepts any `role` value in handshake; no validation against an allowed-role set. |

## Update Rules

- Add or update an entry when a structural limitation is discovered or resolved.
- Link roadmap items here instead of burying accepted gaps in roadmap item prose.
- Prefer one file per debt item when explanation, cleanup triggers, or mitigation details need more than a sentence.
- Use the [tech debt template](../guidelines/tech-debt-template.md) when creating new items.
