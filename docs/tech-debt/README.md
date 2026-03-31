# Tech Debt Register

This directory tracks active structural debt that should survive an individual
task or PR. Use it for accepted limitations, cleanup triggers, and
architectural gaps that still matter after the current change is done.

## Active Items

| Item | Priority | Affected areas | Summary |
|------|----------|----------------|---------|
| [Roadmap docs drifting into issue tracking](roadmap-doc-drift-into-issue-tracking.md) | Medium | `docs/roadmap/`, guidelines | Roadmap docs can slowly pick up task-level progress and start competing with the external issue tracker. |
| [API layer WorldModel coupling](api-worldmodel-coupling.md) | Medium | `kiki-api`, `kiki-dcs` | `kiki-api` still imports DCS adapter internals for world-model reconciliation instead of consuming a trait-based interface. |
| [Code-driven rule engine](code-driven-rule-engine.md) | Medium | `kiki-core` | `RuleEngine` still uses hard-coded if statements; adding rules requires a code change and recompile. |
| [Exact-match-only IPC version checking](no-ipc-version-negotiation.md) | Low | `contracts/`, `kiki-runtime`, `kiki-dcs`, `rio/` | WebSocket handshake still checks exact version match with no semantic-version range or graceful degradation. |
| [No Cargo release profiles](no-cargo-release-profiles.md) | Medium | Root `Cargo.toml`, all crates | No LTO, no `codegen-units = 1`, and no symbol stripping are configured in Cargo release profiles. |
| [IPC token file permissions race](ipc-token-file-permissions-race.md) | Low | `kiki-core` | Token files are still briefly world-readable on Unix between write and chmod; atomic restricted-mode creation needs platform-specific APIs. |
| [Stream Comms Schema Loose Typing](stream-comms-schema-loose-typing.md) | Low | `contracts/schemas/state-comms-payload.schema.json`, `crates/kiki-api/src/stream.rs`, `rio/src/contracts/generated-types.ts` | The stream comms schema remains looser than the unified-state schema, producing `{ [k: string]: unknown }` types and allowing `comms: null`. |
| [WS handshake role enforcement](ws-handshake-role-enforcement.md) | Low | `kiki-runtime` | Core WebSocket handshake still accepts any `role` value with no validation against an allowed-role set. |
| [Unused Rio WS Server on Port 7210](unused-rio-ws-server.md) | Low | `rio/src/transport/ws.ts`, `rio/src/index.ts`, `kiki-core` config registry | Rio starts a WS server on :7210 with zero production callers; the actual Core-Rio path uses :7200 (Rio connects outbound as client). |
| [Subscription catalog disconnected](subscription-catalog-disconnected.md) | Medium | `kiki-api` subscriptions, stream | `SubscriptionManager` has empty catalog after catalog JSON deletion; delta subscriptions silently reject all IDs. |
| [Dual snapshot in runtime](dual-snapshot-in-runtime.md) | Low | `kiki-runtime`, `kiki-api` | BIOS extraction + phase derivation runs twice per packet (CoreRuntime + WorldModel); double HashMap clone cost. |
| [Hardcoded aircraft and JSON path](hardcoded-aircraft-and-json-path.md) | Medium | `kiki-runtime`, `kiki-dcs` replay | CoreRuntime hardcodes "F-14B" and relative DCS-BIOS JSON path; fails silently in non-repo-root working directories. |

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
