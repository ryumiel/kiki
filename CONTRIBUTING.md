# Contributing to Kiki

Thank you for contributing.

`AGENTS.md` is the repository entry point. This file is the canonical home for
commit policy, pull request policy, and shared hook usage.

## Getting Started

For step-by-step workflow guidance (picking work, creating issues, post-merge
obligations), see [WORKFLOW.md](WORKFLOW.md).

Start with [AGENTS.md](AGENTS.md) for:
- Golden Path (end-to-end flow)
- Setup, run, and test commands
- Repository map and documentation process

This repository uses shared hooks from `scripts/hooks`; `npm install` at the repo root configures
them automatically via the `prepare` script. If hooks stop running after local Git config changes,
re-run `git config core.hooksPath scripts/hooks`.
Optional convenience: `git config commit.template .gitmessage.txt`.

## Repository Declarations

The values the [Documentation Standard](docs/guidelines/documentation-standard.md) (AFDS v3) asks the repository-rules document to declare.

- **Language:** durable documents are written in English (AFDS §8 rule 9).
- **Documentation release cycle:** 90 days, the AFDS default (AFDS §11). It bounds `Unenforced until` markers and the life of transitional tables such as the decision-record "Formerly" map once it lands.
- **Issue tracker:** GitHub Issues in this repository.
- **Harness working directories:** [docs/harness/external-harness-boundary.md](docs/harness/external-harness-boundary.md) is the declaring document (AFDS §3); its glob list is pending migration work listed in AFDS §10.
- **Read-set budget:** 20,000 words (AFDS §7.6); [AGENTS.md](AGENTS.md) marks the required-reading block, pending the same migration.

### Documentation verification coverage

How each AFDS §7.4 verification family is covered today. "Reviewed" names the bold item in the [Change Review Checklist](docs/guidelines/documentation-checklists.md#change-review-checklist). Target checks per family are named in AFDS §7.4; each ships warn-only and is promoted to failing one release cycle after it lands. A requirement is not waived because its method is manual.

| Family | Method today | Owner | When |
|---|---|---|---|
| `links-and-paths` | Markdown links: `node scripts/validate-doc-paths.mjs` (root-relative and `../`-stripped resolutions still accepted), run by `npm run validate:docs`, by `scripts/hooks/pre-commit` on commits that stage `.md`, `.rs`, or `.ts` files, and by the Documentation Validation workflow on PRs matching the `paths` filter in `.github/workflows/docs.yml` (Markdown, `docs/`, `contracts/`, Rust sources, Rio TypeScript sources, and the validators themselves; desktop TypeScript is not in the filter). Strict file-relative resolution, inline-code paths, and decision-record citations outside Markdown: reviewed ("Links-and-paths") until the script covers them | PR reviewer | commits staging `.md`, `.rs`, or `.ts` files (hook); PRs matching the docs workflow path filter (CI); review |
| `index-completeness` | Reviewed ("Index-completeness", "MAP.md changed"); `npm run check:docs:conformance` reports likely `MAP.md` coverage gaps, advisory; target script pending | PR reviewer; maintainers at gardening | review; gardening |
| `harness-boundary` | Reviewed ("Harness-boundary") with `git ls-files -- <glob>` per declared glob; the glob list itself is pending (AFDS §10) | PR reviewer; maintainers at gardening | review; gardening |
| `decision-records` | Reviewed ("Decision-records", "Decision record changed", "Decision record deleted or renamed"); `npm run check:docs:conformance` checks record headings, advisory, and still expects the pre-v3 set (`Status`, `Alternatives considered`) until the record migration updates it | PR reviewer | review |
| `read-set` | Reviewed ("Read-set") with `wc -w` over the marked required-reading block; the block and the budget declaration in `AGENTS.md` are pending (AFDS §10) | PR reviewer; maintainers at gardening | review; gardening |
| `structure` | `npm run lint:markdown` for Markdown shape, run by the pre-commit hook when Markdown is staged and by CI on matching PRs; reviewed ("Structure", "Rule changed") for paths, status lines, `MAP.md` placement, and §7.7 markers; `npm run check:docs:conformance` placeholder and heading checks, advisory; known pre-existing gaps are listed in AFDS §10 | PR reviewer | every commit with Markdown (hook); CI on matching PRs; review |

Automation beyond this is added when recurring misses or repository growth justify it (AFDS §7.4). A PR that adds, removes, or renames a check updates this table in the same PR.

## Commit Policy

- Use Conventional Commits with `type(scope): subject` or `type: subject`; scope is optional but recommended when it adds signal.
- Allowed types: `feat`, `fix`, `refactor`, `perf`, `style`, `test`, `docs`, `build`, `ops`, `chore`.
- Keep the subject imperative, do not end it with a period, and keep it at or under 80 characters.
- If you add a body, leave one blank line after the subject and wrap each body line at 80 characters.
- A blank body is only acceptable when the change is too trivial to need extra context. If the reader might ask why, what changed behavior, or what follow-up is implied, add a body.
- Use the body for intent, behavior changes, follow-up context, or migration notes. Explain why the change exists and any behavior shifts; do not just restate file moves.
- If you add footers, separate them from the body with one blank line. Use footers for issue links, follow-ups, or breaking-change notes.
- The shared `commit-msg` hook enforces the header format, the no-trailing-period rule, the 80-character subject cap, the blank line after the subject, and 80-character body wrapping. It does not require a body because triviality is a judgment call.

## Pull Request Policy

PR titles and descriptions must follow the [PR Guideline](docs/guidelines/pr-guideline.md).
Code review follows the priorities and workflow in the [Code Review Guideline](docs/guidelines/code-review-guideline.md),
with domain-specific checks in [review-rust.md](docs/guidelines/review-rust.md),
[review-typescript.md](docs/guidelines/review-typescript.md), [review-domain.md](docs/guidelines/review-domain.md),
and [Dependency Audit Guideline](docs/guidelines/dependency-audit-guideline.md).

Keep durable docs, contracts, and verification aligned in the same PR when behavior,
boundaries, or workflows change.

Before opening a PR, run the
[Documentation Impact Gate](docs/guidelines/documentation-checklists.md#documentation-impact-gate)
and record either the docs/contracts updated or the no-update rationale in the
PR description.

Every PR should answer:

- **Interface changed?**
  - Update authoritative JSON schemas in `contracts/`.
  - Update related `docs/ipc/` examples and explanations.
  - Update the affected end-to-end tests (`desktop/e2e/`, `rio/tests/e2e/`).
  - Register a new contract artifact under its tier in [contracts/README.md](contracts/README.md).
- **Docs/code moved or new major path added?**
  - Update [MAP.md](MAP.md) and the owning bucket index.
- **Root workflow changed?**
  - Update [AGENTS.md](AGENTS.md).
- **Major module added or reshaped?**
  - Add or update breadcrumb documentation in the module's parent directory or relevant overview file.
- **Durable decision made or changed?**
  - Add or update the decision record for the topic in `docs/adr/` (AFDS §5.7).
  - A record change this PR's code makes necessary is named first in the PR summary; any other record change is its own PR (AFDS §7.2).
- **New structural debt discovered?**
  - Update `docs/tech-debt/`.
- **New tricky logic introduced?**
  - Add or update the owning module doc or canonical architecture/IPC/spec doc, then link it from the primary documentation if discoverability would otherwise suffer.
- **Harness boundary changed?**
  - Update `docs/harness/` to reflect any external orchestration or harness-assumption changes.
- **Shipped tool or CI workflow changed?**
  - Update `docs/tools/` when a tool's subcommands, flags, defaults, or safety behavior change; update `docs/ci/` when a workflow's shape changes.
- **Rule changed in [AGENTS.md](AGENTS.md), this file, or `docs/guidelines/`?**
  - The rule change is this PR's subject; its check, checklist item, or §7.7 marker is updated in the same PR; a change to AFDS §4–§7 appends a §11.1 line (AFDS §7.2, §11).

## Post-Merge

After a PR is merged, verify the linked issue is closed and handle any
follow-through. See [WORKFLOW.md § Post-Merge](WORKFLOW.md#post-merge) for the full checklist.

## Third-Party Code

The `third_party/` directory contains submodules (e.g., `dcs-bios`) which have their own contributing guides. Do not apply these project rules to those submodules; follow their respective upstream guidelines.
