# Tech Debt Register

This directory tracks active structural debt that should survive an individual
task or PR. Use it for accepted limitations, cleanup triggers, and
architectural gaps that still matter after the current change is done.

## Active Items

| Item | Priority | Affected areas | Summary |
|------|----------|----------------|---------|
| [Roadmap docs drifting into issue tracking](roadmap-doc-drift-into-issue-tracking.md) | Medium | `docs/roadmap/`, guidelines | Roadmap docs can slowly pick up task-level progress and start competing with the external issue tracker. |
| [VR SHM multi-consumer gap](vr-shm-multi-consumer.md) | Medium | `kiki-vr`, `kiki-vr-compositor`, `openxr-layer`, desktop preview | VR Preview and the OpenXR layer cannot reliably consume the same shared-memory stream at the same time. |
| [API layer WorldModel coupling](api-worldmodel-coupling.md) | Medium | `kiki-api`, `kiki-dcs` | `kiki-api` still imports DCS adapter internals for world-model reconciliation instead of consuming a trait-based interface. |
| [Code-driven rule engine](code-driven-rule-engine.md) | Medium | `kiki-core` | `RuleEngine` still uses hard-coded if statements; adding rules requires a code change and recompile. |
| [Audio callback panic safety](audio-callback-panic-safety.md) | Medium | `kiki-runtime` | Audio callbacks still have no `catch_unwind`; thread death goes silent with no detection. See doc for per-callback risk analysis. |
| [Elevated helper testability gap](elevated-helper-testability-gap.md) | Medium | `crates/kiki-elevated-helper`, Windows install/restore path | The elevated helper still cannot participate in normal non-elevated automated tests because the binary requires administrator launch and keeps its privileged logic in `main.rs`. |
| [Exact-match-only IPC version checking](no-ipc-version-negotiation.md) | Low | `contracts/`, `kiki-runtime`, `kiki-dcs`, `rio/` | WebSocket handshake still checks exact version match with no semantic-version range or graceful degradation. |
| [Desktop CSS minify warning](desktop-css-minify-warning.md) | Low | `desktop/`, frontend build pipeline | `npm run build` still succeeds with an esbuild CSS minify warning, reducing confidence in clean frontend validation output. |
| [No Cargo release profiles](no-cargo-release-profiles.md) | Medium | Root `Cargo.toml`, all crates | No LTO, no `codegen-units = 1`, and no symbol stripping are configured in Cargo release profiles. |
| [IPC token file permissions race](ipc-token-file-permissions-race.md) | Low | `kiki-core` | Token files are still briefly world-readable on Unix between write and chmod; atomic restricted-mode creation needs platform-specific APIs. |
| [Stream Comms Schema Loose Typing](stream-comms-schema-loose-typing.md) | Low | `contracts/schemas/state-comms-payload.schema.json`, `crates/kiki-api/src/stream.rs`, `rio/src/contracts/generated-types.ts` | The stream comms schema remains looser than the unified-state schema, producing `{ [k: string]: unknown }` types and allowing `comms: null`. |
| [WS handshake role enforcement](ws-handshake-role-enforcement.md) | Low | `kiki-runtime` | Core WebSocket handshake still accepts any `role` value with no validation against an allowed-role set. |
| [Shared Audio/Control WebSocket](shared-audio-control-websocket.md) | Medium | `kiki-runtime` (`ws_connection.rs`, `ws_inbound.rs`), `rio` (`coordinator.ts`) | Under concurrent `tool_request` + TTS audio, control message processing can delay audio frame delivery by the duration of tool execution. Mitigated by lock-free mixer and Rio batching, but not eliminated. |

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
