# External Harness Boundary

## Purpose

This repository is designed to work with external execution harnesses and AI agents without turning the repo itself into a live task tracker. The repo stores durable technical truth; the harness owns active execution state.

## Repository-Owned Durable Truth

- [AGENTS.md](../../AGENTS.md) for root orientation
- [MAP.md](../../MAP.md) for canonical file discovery
- [docs/arch/](../arch/) for system shape and boundaries
- [docs/adr/](../adr/) for accepted decisions
- [docs/ipc/](../ipc/) for protocol narratives and examples
- [contracts/](../../contracts/) for authoritative interfaces
- [docs/tech-debt/](../tech-debt/) for structural debt that outlives a single task
- module-local `README.md` and `architecture.md` files for code-adjacent ownership details

## Harness-Owned Active State

- task plans and progress trackers
- temporary working notes
- per-run orchestration logs
- scratch prompts or intermediate reasoning artifacts
- session-only context that does not belong in durable repo docs

## Expected Inputs From a Harness

- a clean or intentionally dirty workspace checkout with file history intact
- the ability to run repository verification commands from [docs/getting-started.md](../getting-started.md)
- willingness to update docs in the same change when contracts, ports, or file paths move

## Stable Handoff Artifacts

- machine-readable contracts in [contracts/](../../contracts/)
- protocol narratives in [docs/ipc/](../ipc/)
- architecture and decision docs in [docs/arch/](../arch/) and [docs/adr/](../adr/)
- reproducible run and test instructions in [docs/getting-started.md](../getting-started.md)

## Reproducibility and Validation

- Use [docs/getting-started.md](../getting-started.md) as the baseline for run and test commands.
- Run `node scripts/validate-doc-paths.mjs` and `node scripts/validate-doc-ports.mjs` when docs or port references change.
- Treat `.omc/` or any other harness-specific working state as non-canonical unless it is explicitly promoted into the documented buckets above.

## Non-Goals

- storing live task state in repo docs
- duplicating contract field definitions outside [contracts/](../../contracts/)
- treating harness-specific scratch files as durable repository knowledge
