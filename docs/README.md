# Documentation

This folder holds durable repository documentation. Start with [README.md](../README.md) for the optional landing-page overview, [AGENTS.md](../AGENTS.md) for the engineering entry point, and [MAP.md](../MAP.md) for canonical file discovery.

## Start Here

- [../README.md](../README.md) — optional landing-page overview
- [../AGENTS.md](../AGENTS.md) — contributor and agent entry point
- [../MAP.md](../MAP.md) — canonical "where is X?" index
- [Getting Started](getting-started.md) — setup, run modes, verification, troubleshooting
- [Specs Index](specs/README.md) — local entry point for product and domain specs
- [Architecture Overview](arch/overview.md) — system shape, topology, and data flow
- [Documentation Standard](guidelines/documentation-standard.md) — AFDS v3 rules for steady-state docs
- [Guidelines Index](guidelines/README.md) — bucket index for `docs/guidelines/`
- [Project Management Model](guidelines/project-management-model.md) — planning vocabulary, ownership, and system-of-record rules
- [Initial Gardening Guide](guidelines/initial-gardening-guide.md) — migration playbook for legacy docs
- [Documentation Checklists](guidelines/documentation-checklists.md) — quick review and gardening checklists
- [Dependency Audit Guideline](guidelines/dependency-audit-guideline.md) — dependency audit, runtime exposure, and lockfile policy
- [Decision Record Template](guidelines/decision-record-template.md) — decision record template and usage notes
- [Module Doc Template](guidelines/module-doc-template.md) — standalone module README/architecture/tests templates

## Canonical Buckets

| Bucket | Responsibility | Entry point |
|--------|----------------|-------------|
| `docs/arch/` | System architecture, topology, and stable boundaries | [arch/overview.md](arch/overview.md) |
| `docs/adr/` | Decision records for cross-module or long-lived choices | [adr/README.md](adr/README.md) |
| `docs/ipc/` | Human-readable protocol docs, examples, and sequences | [ipc/README.md](ipc/README.md) |
| `contracts/` | Authoritative machine-readable schemas and shared data files | [../contracts/](../contracts/) |
| `docs/specs/` | Product and domain behavior | [specs/README.md](specs/README.md) |
| `docs/roadmap/` | Roadmap direction, target outcomes, and sequencing | [roadmap/README.md](roadmap/README.md) |
| `docs/tech-debt/` | Structural debt that should survive individual tasks | [tech-debt/README.md](tech-debt/README.md) |
| `docs/harness/` | External harness assumptions and integration boundary | [harness/external-harness-boundary.md](harness/external-harness-boundary.md) |
| `docs/guidelines/` | Stable repo guidance and process rules | [guidelines/README.md](guidelines/README.md) |
| `docs/tools/` | Runbooks for shipped tools | [tools/](tools/) |
| `docs/ci/` | CI pipeline notes | [ci/](ci/) |

## Supporting Docs

- [knowledge/README.md](knowledge/README.md) — Kiki-authored external integration knowledge about systems we do not own
- [knowledge/references/README.md](knowledge/references/README.md) — copied upstream or vendor reference material, not Kiki-owned truth
- [arch/ui-observability.md](arch/ui-observability.md) — desktop and VR feedback surfaces, signal ownership, and correlation model
- [../desktop/README.md](../desktop/README.md) — desktop frontend entry point and runbook links
- [../crates/kiki-dcs/src/vaicom/README.md](../crates/kiki-dcs/src/vaicom/README.md) — VAICOM adapter module entry point and local docs

## Notes

- `docs/knowledge/` is reserved for Kiki-authored external integration knowledge; copied upstream or vendor material sits under `docs/knowledge/references/`, labeled as copied, and is never the canonical source of truth for repo behavior.
- Local module docs under `desktop/README.md`, `crates/*/src/README.md`, and `architecture.md` remain the preferred place for module-specific ownership and testing notes.
- When files move, update [MAP.md](../MAP.md) in the same change.
