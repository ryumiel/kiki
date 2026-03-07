# Documentation

This folder holds durable repository documentation. Start with [AGENTS.md](../AGENTS.md) for the root entry point and [MAP.md](../MAP.md) for canonical file discovery.

## Start Here

- [Getting Started](getting-started.md) — setup, run modes, verification, troubleshooting
- [Architecture Overview](arch/overview.md) — system shape, topology, and data flow
- [Documentation Standard](guidelines/documentation-standard.md) — AFDS v2 rules for steady-state docs
- [Initial Gardening Guide](guidelines/initial-gardening-guide.md) — migration playbook for legacy docs
- [Initial Gardening Inventory](guidelines/initial-gardening-inventory.md) — target structure, current classification, and deferred cleanup

## Canonical Buckets

| Bucket | Responsibility | Entry point |
|--------|----------------|-------------|
| `docs/arch/` | System architecture, topology, and stable boundaries | [arch/overview.md](arch/overview.md) |
| `docs/adr/` | Accepted architecture and design decisions | [adr/README.md](adr/README.md) |
| `docs/ipc/` | Human-readable protocol docs, examples, and sequences | [ipc/README.md](ipc/README.md) |
| `contracts/` | Authoritative machine-readable schemas and shared data files | [../contracts/](../contracts/) |
| `docs/specs/` | Product and domain behavior | [specs/comms-intents.md](specs/comms-intents.md) |
| `docs/roadmap/` | Milestone-level direction and sequencing | [roadmap/README.md](roadmap/README.md) |
| `docs/tech-debt/` | Structural debt that should survive individual tasks | [tech-debt/README.md](tech-debt/README.md) |
| `docs/harness/` | External harness assumptions and integration boundary | [harness/external-harness-boundary.md](harness/external-harness-boundary.md) |
| `docs/guidelines/` | Stable repo guidance and process rules | [guidelines/documentation-standard.md](guidelines/documentation-standard.md) |

## Supporting Docs

- [design/README.md](design/README.md) — active feature design docs and implementation plans
- [knowledge/README.md](knowledge/README.md) — Kiki-authored supporting knowledge, pitfalls, and field notes
- [references/README.md](references/README.md) — external and vendor reference material, not Kiki-owned truth
- [archive/README.md](archive/README.md) — historical planning and superseded docs
- [../desktop/README.md](../desktop/README.md) — desktop launcher frontend entry point and runbook links
- [../crates/kiki-dcs/src/vaicom/README.md](../crates/kiki-dcs/src/vaicom/README.md) — VAICOM adapter module entry point and local docs

## Notes

- `docs/design/` remains active only for feature work that is still being shaped; stable implemented cross-cutting architecture belongs in `docs/arch/`, historical completed plans belong in `docs/archive/`, and roadmap source analyses can live in `docs/roadmap/` when they primarily drive milestone sequencing.
- `docs/knowledge/` is for Kiki-authored supporting knowledge, while `docs/references/` is for upstream or vendor material that is useful locally but is not the canonical source of truth for repo behavior.
- Local module docs under `desktop/README.md`, `crates/*/src/README.md`, and `architecture.md` remain the preferred place for module-specific ownership and testing notes.
- When files move, update [MAP.md](../MAP.md) in the same change.
