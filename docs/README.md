# Documentation

This folder holds durable repository documentation. Start with [README.md](../README.md) for the optional landing-page overview, [AGENTS.md](../AGENTS.md) for the engineering entry point, and [MAP.md](../MAP.md) for canonical file discovery.

## Start Here

- [../README.md](../README.md) — optional landing-page overview
- [../AGENTS.md](../AGENTS.md) — contributor and agent entry point
- [../MAP.md](../MAP.md) — canonical "where is X?" index
- [Getting Started](getting-started.md) — setup, run modes, verification, troubleshooting
- [Specs Index](specs/README.md) — local entry point for product and domain specs
- [Architecture Overview](arch/overview.md) — system shape, topology, and data flow
- [Documentation Standard](guidelines/documentation-standard.md) — AFDS v2 rules for steady-state docs
- [Initial Gardening Guide](guidelines/initial-gardening-guide.md) — migration playbook for legacy docs
- [Documentation Checklists](guidelines/documentation-checklists.md) — quick review and gardening checklists
- [ADR Template](guidelines/adr-template.md) — standalone ADR template
- [Module Doc Template](guidelines/module-doc-template.md) — standalone module README/architecture/tests templates

## Canonical Buckets

| Bucket | Responsibility | Entry point |
|--------|----------------|-------------|
| `docs/arch/` | System architecture, topology, and stable boundaries | [arch/overview.md](arch/overview.md) |
| `docs/adr/` | Accepted architecture and design decisions | [adr/README.md](adr/README.md) |
| `docs/ipc/` | Human-readable protocol docs, examples, and sequences | [ipc/README.md](ipc/README.md) |
| `contracts/` | Authoritative machine-readable schemas and shared data files | [../contracts/](../contracts/) |
| `docs/specs/` | Product and domain behavior | [specs/README.md](specs/README.md) |
| `docs/roadmap/` | Milestone-level direction and sequencing | [roadmap/README.md](roadmap/README.md) |
| `docs/tech-debt/` | Structural debt that should survive individual tasks | [tech-debt/README.md](tech-debt/README.md) |
| `docs/harness/` | External harness assumptions and integration boundary | [harness/external-harness-boundary.md](harness/external-harness-boundary.md) |
| `docs/guidelines/` | Stable repo guidance and process rules | [guidelines/documentation-standard.md](guidelines/documentation-standard.md) |

## Supporting Docs

- [knowledge/README.md](knowledge/README.md) — Kiki-authored external integration knowledge about systems we do not own
- [references/README.md](references/README.md) — external and vendor reference material, not Kiki-owned truth
- [../desktop/README.md](../desktop/README.md) — desktop launcher frontend entry point and runbook links
- [../crates/kiki-dcs/src/vaicom/README.md](../crates/kiki-dcs/src/vaicom/README.md) — VAICOM adapter module entry point and local docs

## Retiring Legacy Buckets

- [design/README.md](design/README.md) — retiring transitional bucket; closed to new entries and slated for removal
- [archive/README.md](archive/README.md) — retiring historical bucket; closed to new entries and slated for removal
- [../.context/README.md](../.context/README.md) — retiring deep-dive bucket; closed to new entries and slated for removal

## Notes

- `docs/design/`, `docs/archive/`, and `/.context/` are repo-local retirement buckets. Do not add new files there; reclassify or delete existing files when touched.
- `docs/knowledge/` is reserved for Kiki-authored external integration knowledge, while `docs/references/` is for upstream or vendor material that is useful locally but is not the canonical source of truth for repo behavior.
- Local module docs under `desktop/README.md`, `crates/*/src/README.md`, and `architecture.md` remain the preferred place for module-specific ownership and testing notes.
- When files move, update [MAP.md](../MAP.md) in the same change.
