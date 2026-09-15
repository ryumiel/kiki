# Tech Debt Register

This directory tracks active structural debt that should survive an individual
task or PR. Use it for accepted limitations, cleanup triggers, and
architectural gaps that still matter after the current change is done.

## Active Items

| Item | Priority | Affected areas | Summary |
|------|----------|----------------|---------|
| [Roadmap docs drifting into issue tracking](roadmap-doc-drift-into-issue-tracking.md) | Medium | `docs/roadmap/`, guidelines | Roadmap docs can slowly pick up task-level progress and start competing with the external issue tracker. |
| [Code-driven rule engine](code-driven-rule-engine.md) | Medium | `kiki-core` | `RuleEngine` still uses hard-coded if statements; adding rules requires a code change and recompile. |
| [Exact-match-only IPC version checking](no-ipc-version-negotiation.md) | Low | `contracts/`, `kiki-runtime`, `kiki-dcs`, `rio/` | WebSocket handshake still checks exact version match with no semantic-version range or graceful degradation. |
| [No Cargo release profiles](no-cargo-release-profiles.md) | Medium | Root `Cargo.toml`, all crates | No LTO, no `codegen-units = 1`, and no symbol stripping are configured in Cargo release profiles. |
| [Cargo audit transitive unsound advisories](cargo-audit-transitive-unsound-advisories.md) | Medium | `.github/workflows/ci.yml`, `.cargo/audit.toml`, Tauri and WebSocket dependency paths | `cargo audit` currently needs narrow ignores for upstream transitive unsound advisories until the dependency stack can be refreshed. |
| [Focused UI events lack ordering tokens](focused-ui-events-lack-ordering-tokens.md) | Low | `crates/kiki-runtime`, `crates/kiki-desktop`, `desktop/src/stores/` | Domain-scoped Tauri events do not carry revisions or sequence tokens, so the desktop can gate lifecycle visibility but cannot prove freshness ordering against hydration snapshots. |
| [IPC token file permissions race](ipc-token-file-permissions-race.md) | Low | `kiki-core` | Token files are still briefly world-readable on Unix between write and chmod; atomic restricted-mode creation needs platform-specific APIs. |
| [Stream Comms Schema Loose Typing](stream-comms-schema-loose-typing.md) | Low | `contracts/schemas/state-comms-payload.schema.json`, `crates/kiki-api/src/stream.rs`, `rio/src/contracts/generated-types.ts` | The stream comms schema remains looser than the unified-state schema, producing `{ [k: string]: unknown }` types and allowing `comms: null`. |
| [WS handshake role enforcement](ws-handshake-role-enforcement.md) | Low | `kiki-runtime` | Core WebSocket handshake still accepts any `role` value with no validation against an allowed-role set. |
| [Unused Rio WS Server on Port 7210](unused-rio-ws-server.md) | Low | `rio/src/transport/ws.ts`, `rio/src/index.ts`, `kiki-core` config registry | Rio starts a WS server on :7210 with zero production callers; the actual Core-Rio path uses :7200 (Rio connects outbound as client). |
| [Hardcoded aircraft name](hardcoded-aircraft-and-json-path.md) | Low | `kiki-runtime`, `kiki-dcs` | CoreRuntime still hardcodes `"F-14B"` when loading aircraft-specific BIOS controls. |
| [VAICOM event listener wildcard bind](vaicom-event-listener-wildcard-bind.md) | Low | `kiki-dcs`, `kiki-runtime` | The VAICOM event listener binds `0.0.0.0` while the state listener and shared listener policy default to loopback. |
| [Unified version source drift](unified-version-source-drift.md) | Low | `contracts/`, `kiki-api`, `rio/`, `docs/ipc/` | Unified-state defaults, fixtures, generated constants, and IPC examples do not yet share a documented version source-of-truth. |
| [Audio E2E observation gap](audio-e2e-observation-gap.md) | Medium | `rio/tests/e2e/`, Rio audio server | Stale client messages and cross-process observation prevent trustworthy audio pipeline coverage. |
| [VR health freshness gap](vr-health-freshness-gap.md) | Medium | VR bridge, desktop diagnostics | Historical activity and unknown consumer liveness can appear as healthy readiness. |
| [Checklist step verification gap](checklist-step-verification-gap.md) | Medium | Checklist engine, runtime | Phase confidence advances steps without completion evidence, and stored terminal state prevents another start. |
| [API control-catalog coupling](api-control-catalog-coupling.md) | Medium | API, DCS adapter, core | Delta subscriptions import adapter catalog types, leaving the plugin decoupling prerequisite open. |
| [Session history storage gap](session-history-storage-gap.md) | Medium | Runtime logging, desktop query | Writer and reader choose different directories, disconnecting persisted history retrieval. |

## Update Rules

- Add or update an entry when active structural debt is discovered or its
  priority or summary changes.
- When debt is resolved, delete the file and remove its entry from this
  register.
- If the resolution produced durable decisions, behavior changes,
  constraints, or maintenance guidance that are not obvious from code alone,
  update the owning docs in the same change rather than keeping a
  resolved-debt archive.
- Link roadmap items here instead of burying accepted gaps in roadmap prose.
- Prefer one file per debt item when the explanation, cleanup trigger, or
  mitigation needs more than a sentence.
- Use the [tech debt template](../guidelines/tech-debt-template.md) when creating new items.
