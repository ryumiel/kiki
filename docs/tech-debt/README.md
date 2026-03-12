# Tech Debt Register

This directory tracks structural debt that should survive individual tasks or PRs. Use it for accepted limitations, cleanup triggers, and architectural gaps that still matter after the current change is done.

## Active Items

| Item | Status | Affected areas | Summary |
|------|--------|----------------|---------|
| [Roadmap docs drifting into issue tracking](roadmap-doc-drift-into-issue-tracking.md) | Accepted debt | `docs/roadmap/`, guidelines | Roadmap docs can slowly pick up task-level progress and start competing with the external issue tracker. |
| [VR SHM multi-consumer gap](vr-shm-multi-consumer.md) | Accepted debt | `kiki-vr`, `kiki-vr-compositor`, `openxr-layer`, desktop preview | VR Preview and the OpenXR layer cannot reliably consume the same shared-memory stream at the same time. |
| [API layer WorldModel coupling](api-worldmodel-coupling.md) | Accepted debt | `kiki-api`, `kiki-dcs` | kiki-api imports DCS adapter internals for world-model reconciliation instead of consuming a trait-based interface. |
| [Unstructured error types](unstructured-error-types.md) | Accepted debt | workspace-wide | Errors propagated as String / Box\<dyn Error\> rather than typed enums; callers cannot match on variants. |
| [Code-driven rule engine](code-driven-rule-engine.md) | Accepted debt | `kiki-core` | RuleEngine uses hard-coded if statements; adding rules requires a code change and recompile. |
| [Audio callback panic safety](audio-callback-panic-safety.md) | Accepted debt | `kiki-runtime` | cpal audio callback has no catch_unwind; a panic silently kills the OS audio thread. |
| [Exact-match-only IPC version checking](no-ipc-version-negotiation.md) | Accepted debt | `contracts/`, `kiki-runtime`, `kiki-dcs`, `rio/` | WebSocket handshake checks exact version match but has no semantic versioning range or graceful degradation. |

## Single-PR Fixes

Small items that do not need their own debt file but should not be forgotten:

| Item | Affected areas | Summary |
|------|----------------|---------|
| Unguarded JSON.parse in Agent WS handler | `rio/src/transport/ws.ts` | `JSON.parse` has no try-catch; a malformed payload crashes the message handler. The audio WS already does this correctly. |
| AgentCoordinator reconnect uses fixed interval | `rio/src/agent/coordinator.ts` | `setInterval(5000)` with no backoff, unlike CoreStateClient which uses exponential backoff. |
| Unsafe Send+Sync on ProcessManager undocumented | `kiki-runtime` | `unsafe impl Send` and `unsafe impl Sync` for a Windows HANDLE with no `// SAFETY:` comment. |
| Elevated helper uses relative patch path | `kiki-elevated-helper` | Patch file path is relative to CWD; should resolve via `std::env::current_exe()`. |
| Speech engine health check is startup-only | `kiki-runtime`, `kiki-speech` | `RecognizerBackend::health_check()` runs once at startup with no periodic re-check during runtime. |

## Update Rules

- Add or update an entry when a structural limitation is discovered or resolved.
- Link roadmap items here instead of burying accepted gaps in roadmap item prose.
- Prefer one file per debt item when explanation, cleanup triggers, or mitigation details need more than a sentence.
- Use the [tech debt template](../guidelines/tech-debt-template.md) when creating new items.
