# Architecture Decision Records

Accepted architecture and design decisions live here. Use ADRs for durable choices, boundary changes, and tradeoffs that should survive beyond any single roadmap item or task run.

## Index

| ADR | Status | Summary |
|-----|--------|---------|
| [ADR-005](adr-005-headless-core-mode.md) | Accepted | Extract runtime services into `kiki-runtime` and add `kiki-headless` without creating a dependency cycle. |
| [ADR-006](adr-006-channel-assignment-rules.md) | Accepted | Define the normative TX-slot to recipient-resolution rules for PTT channel handling. |
| [ADR-007](adr-007-intent-routing-radio-gating.md) | Accepted | Make Core-owned routing and radio gating rules the canonical validation model for comms execution. |
| [ADR-008](adr-008-dcs-source-selection.md) | Accepted | Define the durable semantic source-selection policy across KikiExport, DCS-BIOS, and VAICOM. |
| [ADR-009](adr-009-aircraft-data-architecture.md) | Accepted | Introduce per-aircraft JSON definition files and device-ID-based TX mapping to replace scattered hardcoded F-14 data. |
| [ADR-010](adr-010-workspace-logging-convention.md) | Accepted | Establish `log` as the workspace logging facade with `tracing` forwarding policy and documented exemptions. |
| [ADR-011](adr-011-ipc-auth-token.md) | Accepted | Startup-generated auth token for all IPC endpoints with constant-time comparison and per-protocol distribution. |
| [ADR-012](adr-012-cors-middleware.md) | Accepted | Deny-all CORS middleware as outermost HTTP layer to block browser-based confused deputy attacks. |
| [ADR-013](adr-013-dedicated-audio-websocket.md) | Accepted | Separate audio frames to dedicated :7202 WebSocket to eliminate head-of-line blocking on the control connection. |
| [ADR-014](adr-014-vr-overlay-shm-multi-reader-protocol.md) | Accepted | Replace the VR overlay SPSC SHM transport with a coherent multi-reader frame publication protocol for OpenXR and preview. |
| [ADR-015](adr-015-gauge-denormalization-tuning.md) | Proposed | Hot-reload gauge LUTs at runtime with CLI tuning commands and standalone calibration workflow. |
| [ADR-016](adr-016-network-config-single-resolve.md) | Accepted | Single `NetworkConfig` resolve per process, at the edge, threaded inward. |
| [ADR-017](adr-017-validated-string-fieldspec.md) | Accepted | Add `ValidatedString { kind: StringKind }` variant to `FieldSpec` for semantically-typed config keys with CLI-layer validation. |
| [ADR-018](adr-018-single-bios-write-path.md) | Accepted | Eliminate `CoreRuntime.snapshot` and consolidate to a single authoritative write path through `WorldModel.snapshot_v2`. |
| [ADR-019](adr-019-wire-format-naming-convention.md) | Accepted | Unify wire-format field naming to `snake_case` (Rust serde default). |
| [ADR-020](adr-020-contract-source-of-truth.md) | Accepted | Rust `ts-rs` is authoritative for code-originated cross-boundary types; JSON Schema for data-originated. |
| [ADR-021](adr-021-provider-neutral-conversations.md) | Accepted | Separate Rio provider ownership and select explicit Core simulation while preserving Core authority and normal defaults. |

## Usage Rules

- Use sequential ADR numbers for new decisions.
- Link accepted ADRs from [MAP.md](../../MAP.md) and the relevant architecture or roadmap docs.
- Keep deep implementation detail in module docs or feature design docs; ADRs should capture the durable "why" and the chosen boundary.
