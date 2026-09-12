# Decision Records

Decision records for choices with cross-module or long-lived consequence: one living record per topic, edited in place, with one history line per change and an append-only list of rejected alternatives. The rules are in [AFDS §5.7](../guidelines/documentation-standard.md) and the template is [decision-record-template.md](../guidelines/decision-record-template.md). A record on `main` is in force, so this registry carries no status column.

This registry is hand-maintained and complete: it lists every record in the folder, every record deleted from it, and how to recover deleted or renamed text. Nothing generates it.

The filenames below still carry the legacy numeric prefix, and the records still carry their old status markers (a `## Status` section in thirteen, a bold `**Status:**` line in `adr-005` through `adr-008`), pre-v3 heading sets without `## Rationale`, `## Rejected alternatives`, or `## Decision history`, and in one case an amendment block. The rename to topic slugs lands in a rename-only PR that also repoints references, appends the `renamed from` history lines, and adds a "Formerly" number-to-slug table; the section migration follows in a second PR, so that `git log --follow` keeps each record's history across the rename (AFDS §8.1, §10).

## Records

| Record | Summary |
|-----|---------|
| [adr-005-headless-core-mode.md](adr-005-headless-core-mode.md) | Extract runtime services into `kiki-runtime` and add `kiki-headless` without creating a dependency cycle. |
| [adr-006-channel-assignment-rules.md](adr-006-channel-assignment-rules.md) | Define the normative TX-slot to recipient-resolution rules for PTT channel handling. |
| [adr-007-intent-routing-radio-gating.md](adr-007-intent-routing-radio-gating.md) | Make Core-owned routing and radio gating rules the canonical validation model for comms execution. |
| [adr-008-dcs-source-selection.md](adr-008-dcs-source-selection.md) | Define the durable semantic source-selection policy across KikiExport, DCS-BIOS, and VAICOM. |
| [adr-009-aircraft-data-architecture.md](adr-009-aircraft-data-architecture.md) | Introduce per-aircraft JSON definition files and device-ID-based TX mapping to replace scattered hardcoded F-14 data. |
| [adr-010-workspace-logging-convention.md](adr-010-workspace-logging-convention.md) | Establish `log` as the workspace logging facade with `tracing` forwarding policy and documented exemptions. |
| [adr-011-ipc-auth-token.md](adr-011-ipc-auth-token.md) | Startup-generated auth token for all IPC endpoints with constant-time comparison and per-protocol distribution. |
| [adr-012-cors-middleware.md](adr-012-cors-middleware.md) | Deny-all CORS middleware as outermost HTTP layer to block browser-based confused deputy attacks. |
| [adr-013-dedicated-audio-websocket.md](adr-013-dedicated-audio-websocket.md) | Separate audio frames to dedicated :7202 WebSocket to eliminate head-of-line blocking on the control connection. |
| [adr-014-vr-overlay-shm-multi-reader-protocol.md](adr-014-vr-overlay-shm-multi-reader-protocol.md) | Replace the VR overlay SPSC SHM transport with a coherent multi-reader frame publication protocol for OpenXR and preview. |
| [adr-015-gauge-denormalization-tuning.md](adr-015-gauge-denormalization-tuning.md) | Hot-reload gauge LUTs at runtime with CLI tuning commands and standalone calibration workflow. |
| [adr-016-network-config-single-resolve.md](adr-016-network-config-single-resolve.md) | Single `NetworkConfig` resolve per process, at the edge, threaded inward. |
| [adr-017-validated-string-fieldspec.md](adr-017-validated-string-fieldspec.md) | Add `ValidatedString { kind: StringKind }` variant to `FieldSpec` for semantically-typed config keys with CLI-layer validation. |
| [adr-018-single-bios-write-path.md](adr-018-single-bios-write-path.md) | Eliminate `CoreRuntime.snapshot` and consolidate to a single authoritative write path through `WorldModel.snapshot_v2`. |
| [adr-019-wire-format-naming-convention.md](adr-019-wire-format-naming-convention.md) | Unify wire-format field naming to `snake_case` (Rust serde default). |
| [adr-020-contract-source-of-truth.md](adr-020-contract-source-of-truth.md) | Rust `ts-rs` is authoritative for code-originated cross-boundary types; JSON Schema for data-originated. The current tier assignment is in [contracts/README.md](../../contracts/README.md). |
| [adr-021-provider-neutral-conversations.md](adr-021-provider-neutral-conversations.md) | Separate Rio provider ownership and select explicit Core simulation while preserving Core authority and normal defaults. |

## Deleted records

No record has been deleted. When a PR deletes a record, it adds one line here with: slug, title, date, PR, why, and the successor slug or "none". If another record absorbed the decision, that record's `## Decision history` also names the deleted slug.

## Finding deleted or renamed records

Git holds every deleted record's text and every rename. From the repository root:

- List deletions under this folder, with the deleting commit:

  ```bash
  git log --diff-filter=D --name-status --format='%h %ad %s' --date=short -- docs/adr/
  ```

- Follow one record through renames:

  ```bash
  git log --follow --name-status --format='%h %ad %s' --date=short -- docs/adr/<slug>.md
  ```

- Print a deleted record's last content from the parent of the deleting commit:

  ```bash
  git show <deleting-commit>^:docs/adr/<old-path>.md
  ```

- Recency needs no list: `git log -- docs/adr/` answers it.
