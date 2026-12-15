# Decision Records

Decision records for choices with cross-module or long-lived consequence: one living record per topic, edited in place, describing the current decision, rationale, consequences, and relevant rejected alternatives. Git commits and PRs own chronological change history. The rules are in [AFDS §5.7](../guidelines/documentation-standard.md) and the template is [decision-record-template.md](../guidelines/decision-record-template.md). A record on `main` is in force, so this registry carries no status column.

This registry is hand-maintained and complete: it lists every record in the folder,
every record deleted from it, and how to recover deleted or renamed text. Nothing
generates it.

The legacy records were renamed from their numeric-prefixed filenames without
deleting or replacing any decision. The complete historical crosswalk follows the
current registry so that `git log --follow` can recover prior history (AFDS §8.1).

## Records

| Record | Summary |
|-----|---------|
| [activity-capability-and-client-boundaries.md](activity-capability-and-client-boundaries.md) | Activities grant domain permissions; capabilities own domain truth; General and Training exclude DCS actions without requiring a registry. |
| [aircraft-data-architecture.md](aircraft-data-architecture.md) | Introduce per-aircraft JSON definition files and device-ID-based TX mapping to replace scattered hardcoded F-14 data. |
| [application-roles-and-local-administration.md](application-roles-and-local-administration.md) | Explicit Frontend/Integration/Rio authority, private local administration, single configuration writer and bounded state recovery. |
| [bios-telemetry-state-ownership.md](bios-telemetry-state-ownership.md) | Eliminate `CoreRuntime.snapshot` and consolidate to a single authoritative write path through `WorldModel.snapshot_v2`. |
| [channel-assignment-rules.md](channel-assignment-rules.md) | Define the normative TX-slot to recipient-resolution rules for PTT channel handling. |
| [ci-platform-ownership-and-merge-gates.md](ci-platform-ownership-and-merge-gates.md) | Linux-primary coverage, native ownership, fail-closed gates, fixture custody and coverage-based Windows retirement. |
| [condition-alert-ownership.md](condition-alert-ownership.md) | Rio owns requested condition alerts across observation gaps and speech delays. Core supplies observations through Integration. |
| [configuration-string-validation.md](configuration-string-validation.md) | Add `ValidatedString { kind: StringKind }` variant to `FieldSpec` for semantically-typed config keys with CLI-layer validation. |
| [contract-source-of-truth.md](contract-source-of-truth.md) | Rust `ts-rs` is authoritative for code-originated cross-boundary types; JSON Schema for data-originated. The current tier assignment is in [contracts/README.md](../../contracts/README.md). |
| [control-catalog-boundary.md](control-catalog-boundary.md) | Put DCS-BIOS subscription decoding behind a Core-owned domain catalog boundary. |
| [conversation-provider-and-core-simulation.md](conversation-provider-and-core-simulation.md) | Rio owns provider sessions; native clients own devices/presentation; explicit Core simulation preserves cockpit authority and normal defaults. |
| [core-rio-audio-transport.md](core-rio-audio-transport.md) | Separate audio frames to dedicated :7202 WebSocket to eliminate head-of-line blocking on the control connection. |
| [dcs-source-selection.md](dcs-source-selection.md) | Define the durable semantic source-selection policy across KikiExport, DCS-BIOS, and VAICOM. |
| [external-markdown-memory-authority.md](external-markdown-memory-authority.md) | Use Rio's dedicated local Git branch as memory authority and synchronize only on explicit request. |
| [feedback-outbox-ownership.md](feedback-outbox-ownership.md) | Rio owns shared originals and receipts across paired clients. Users control external sharing. |
| [gauge-denormalization-tuning.md](gauge-denormalization-tuning.md) | Hot-reload gauge LUTs at runtime with CLI tuning commands and standalone calibration workflow. |
| [general-configuration-ownership.md](general-configuration-ownership.md) | Rio owns one General configuration across paired clients and binds a revision to each admitted turn. |
| [headless-core-composition.md](headless-core-composition.md) | Extract runtime services into `kiki-runtime` and add `kiki-headless` without creating a dependency cycle. |
| [http-cross-origin-policy.md](http-cross-origin-policy.md) | Deny-all CORS middleware as outermost HTTP layer to block browser-based confused deputy attacks. |
| [intent-routing-radio-gating.md](intent-routing-radio-gating.md) | Make Core-owned routing and radio gating rules the canonical validation model for comms execution. |
| [ipc-authentication.md](ipc-authentication.md) | Startup-generated auth token for all IPC endpoints with constant-time comparison and per-protocol distribution. |
| [live-action-feedback.md](live-action-feedback.md) | Each live action response drives feedback once in the client responsible for that input. |
| [mission-timer-ownership.md](mission-timer-ownership.md) | Rio owns mission timer requests, expiry and pending speech across observation gaps. |
| [native-client-transport.md](native-client-transport.md) | One private ordered local stream for the first same-Mac client, independently of provider transport. |
| [network-configuration-resolution.md](network-configuration-resolution.md) | Single `NetworkConfig` resolve per process, at the edge, threaded inward. |
| [realtime-provider-transport.md](realtime-provider-transport.md) | Rio-owned direct WebSocket for the first OpenAI adapter; native WebRTC remains evidence-driven. |
| [remote-client-deployment.md](remote-client-deployment.md) | iOS remains client-only on a user-managed LAN, independently of remote capability transport, with one supported remote protocol version. |
| [rio-protected-pairing.md](rio-protected-pairing.md) | Establish Rio identity from a host-issued invitation and preserve installation authorization across restarts. |
| [standalone-training-state-ownership.md](standalone-training-state-ownership.md) | Keep the paired Training scene on one native authoring attachment and require a fresh drill after owner loss. |
| [vr-overlay-shared-memory-protocol.md](vr-overlay-shared-memory-protocol.md) | Replace the VR overlay SPSC SHM transport with a coherent multi-reader frame publication protocol for OpenXR and preview. |
| [wire-format-naming-convention.md](wire-format-naming-convention.md) | Unify wire-format field naming to `snake_case` (Rust serde default). |
| [workspace-logging-convention.md](workspace-logging-convention.md) | Establish `log` as the workspace logging facade with `tracing` forwarding policy and documented exemptions. |

## Formerly

| Current slug | Former filename |
|-----|---------|
| `aircraft-data-architecture.md` | `adr-009-aircraft-data-architecture.md` |
| `bios-telemetry-state-ownership.md` | `adr-018-single-bios-write-path.md` |
| `channel-assignment-rules.md` | `adr-006-channel-assignment-rules.md` |
| `configuration-string-validation.md` | `adr-017-validated-string-fieldspec.md` |
| `contract-source-of-truth.md` | `adr-020-contract-source-of-truth.md` |
| `conversation-provider-and-core-simulation.md` | `adr-021-provider-neutral-conversations.md` |
| `core-rio-audio-transport.md` | `adr-013-dedicated-audio-websocket.md` |
| `dcs-source-selection.md` | `adr-008-dcs-source-selection.md` |
| `gauge-denormalization-tuning.md` | `adr-015-gauge-denormalization-tuning.md` |
| `headless-core-composition.md` | `adr-005-headless-core-mode.md` |
| `http-cross-origin-policy.md` | `adr-012-cors-middleware.md` |
| `intent-routing-radio-gating.md` | `adr-007-intent-routing-radio-gating.md` |
| `ipc-authentication.md` | `adr-011-ipc-auth-token.md` |
| `network-configuration-resolution.md` | `adr-016-network-config-single-resolve.md` |
| `vr-overlay-shared-memory-protocol.md` | `adr-014-vr-overlay-shm-multi-reader-protocol.md` |
| `wire-format-naming-convention.md` | `adr-019-wire-format-naming-convention.md` |
| `workspace-logging-convention.md` | `adr-010-workspace-logging-convention.md` |

## Deleted records

No record has been deleted. When a PR deletes a record, it adds one line here with: slug, title, date, PR, why, and the successor slug or "none".

## Finding deleted or renamed records

Git holds previous versions, edits, and deleted text, and can follow records through renames. Use a checkout with the relevant history; a shallow clone may need `git fetch --unshallow` first. From the repository root:

- Inspect changes to a current record, including before a rename:

  ```bash
  git log --follow -p -- docs/adr/<slug>.md
  ```

- Print a previous version using the path that existed at that commit (the
  rename log below and the Formerly table help locate the old path):

  ```bash
  git show <commit>:docs/adr/<path-at-that-commit>.md
  ```

- Inspect the commit message with `git show --no-patch <commit>`. When it
  identifies a PR, open that PR in this repository for review discussion and
  change rationale; older direct commits may have no associated PR.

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
