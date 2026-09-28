# External Harness Boundary

## Purpose

This repository is designed to work with external execution harnesses and AI agents without turning the repo itself into a live task tracker. The repo stores durable technical truth; the harness owns active execution state.

## Repository-Owned Durable Truth

- [README.md](../../README.md) for the product overview and high-level entry point
- [AGENTS.md](../../AGENTS.md) for root orientation
- [MAP.md](../../MAP.md) for canonical file discovery
- [docs/arch/](../arch/) for system shape and boundaries
- [docs/adr/](../adr/) for accepted decisions
- [docs/ipc/](../ipc/) for protocol narratives and examples
- [contracts/](../../contracts/) for authoritative interfaces
- [docs/knowledge/README.md](../knowledge/README.md) for Kiki-authored external integration knowledge
- [docs/tech-debt/](../tech-debt/) for structural debt that outlives a single task
- module-local `README.md` and `architecture.md` files for code-adjacent ownership details

Old scratch directories and recreated side buckets are non-canonical and should be reclassified or deleted rather than treated as durable repo truth.

## Harness-Owned Active State

- task plans and progress trackers
- temporary working notes
- per-run orchestration logs
- scratch prompts or intermediate reasoning artifacts
- session-only context that does not belong in durable repo docs

## Declared Harness Working Directories

This repository declares the following harness working directories, as the gitignore globs that name them (AFDS §3):

| Glob | What it holds |
|------|---------------|
| `.claude` | Claude Code's local configuration and its worktrees |
| `.ephemeral/` | Ephemeral working documents: designs, plans, and per-run state |
| `.omc/` | Harness-specific working state |
| `.worktrees/` | Git worktrees created for parallel work |

Every declared path is gitignored, and nothing under it is ever tracked. The verification methods and their limits are owned by [AFDS §7.4](../guidelines/documentation-standard.md#74-verification-coverage). A harness that needs another working directory adds the glob here and to [.gitignore](../../.gitignore) in the same PR, rather than writing into a tracked bucket.

## Verification Boundary

Repository verification may inspect the declared paths and eligible policy sources selected for a check, but it must not enumerate harness-owned active state to discover more cases. Reading an eligible working-tree ignore file does not require that file to be tracked and does not authorize discovery of every untracked ignore scope.

Automated evidence is bounded: a Git probe result describes that probe, and a tracked-path check identifies tracked leakage. Neither proves that all possible paths are ignored. Negation effectiveness and policy outside the sampled coverage are reviewed through the [Harness-boundary checklist](../guidelines/documentation-checklists.md#change-review-checklist). The repository tooling does not replace Git's ignore semantics with its own matcher.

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
- Run `npx --yes -- markdownlint-cli2 --config .markdownlint.json <changed markdown files>` when markdown changes.
- Run `node scripts/validate-doc-paths.mjs` when docs, paths, or links change.
- Run `node scripts/validate-doc-ports.mjs` when architecture docs or port references change.
- Treat anything under a declared harness working directory, and any other harness-specific working state, as non-canonical unless it is explicitly promoted into the documented buckets above.

## Non-Goals

- storing live task state in repo docs
- duplicating contract field definitions outside [contracts/](../../contracts/)
- treating harness-specific scratch files as durable repository knowledge
