# Tech Debt Register

This directory tracks structural debt that should survive individual tasks or PRs. Use it for accepted limitations, cleanup triggers, and architectural gaps that still matter after the current change is done.

## Active Items

| Item | Status | Affected areas | Summary |
|------|--------|----------------|---------|
| [Roadmap docs drifting into issue tracking](roadmap-doc-drift-into-issue-tracking.md) | Accepted debt | `docs/roadmap/`, guidelines | Roadmap docs can slowly pick up task-level progress and start competing with the external issue tracker. |
| [VR SHM multi-consumer gap](vr-shm-multi-consumer.md) | Accepted debt | `kiki-vr`, `kiki-vr-compositor`, `openxr-layer`, desktop preview | VR Preview and the OpenXR layer cannot reliably consume the same shared-memory stream at the same time. |

## Update Rules

- Add or update an entry when a structural limitation is discovered or resolved.
- Link roadmap items here instead of burying accepted gaps in roadmap item prose.
- Prefer one file per debt item when explanation, cleanup triggers, or mitigation details need more than a sentence.
- Use the [tech debt template](../guidelines/tech-debt-template.md) when creating new items.
