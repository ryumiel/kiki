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

## Usage Rules

- Use sequential ADR numbers for new decisions.
- Link accepted ADRs from [MAP.md](../../MAP.md) and the relevant architecture or roadmap docs.
- Keep deep implementation detail in module docs or feature design docs; ADRs should capture the durable "why" and the chosen boundary.
