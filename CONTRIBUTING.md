# Contributing to Kiki

Thank you for contributing.

`AGENTS.md` is the repository entry point. This file is the canonical home for
commit policy, pull request policy, and shared hook usage.

## Getting Started

For step-by-step workflow guidance (picking work, creating issues, post-merge
obligations), see [WORKFLOW.md](WORKFLOW.md).

Start with [AGENTS.md](AGENTS.md) for:
- Golden Path (end-to-end flow)
- Repository map and documentation process

Use [getting started](docs/getting-started.md) for setup and run instructions
and [Running Tests](docs/getting-started.md#running-tests) for test guidance.

This repository uses shared hooks from `scripts/hooks`; `npm install` at the repo root configures
them automatically via the `prepare` script. If you already use a custom
`core.hooksPath`, merge these hooks into that setup instead of overwriting it
blindly. If hooks stop running after local Git config changes, re-run
`git config core.hooksPath scripts/hooks` only when it is the intended setup.
*(Reviewed: documentation checklist "contribution policy")*
Optional convenience: `git config commit.template .gitmessage.txt`.

## Repository Declarations

The values the [Documentation Standard](docs/guidelines/documentation-standard.md) (AFDS v3) asks the repository-rules document to declare.

- **Language:** durable documents are written in English (AFDS §8 rule 9).
- **Documentation release cycle:** 90 days, the AFDS default (AFDS §11). It bounds `Unenforced until` markers and the life of transitional tables such as the decision-record "Formerly" map once it lands.
- **Issue tracker:** GitHub Issues in this repository.
- **Harness working directories:** [docs/harness/external-harness-boundary.md](docs/harness/external-harness-boundary.md) is the declaring document (AFDS §3); its "Declared Harness Working Directories" table is the glob list.
- **Read-set budget:** 20,000 words (AFDS §7.6); [AGENTS.md](AGENTS.md) selects its bounded required-reading graph. `npm run check:docs:read-set` reports its raw-byte count and graph findings advisory; the [Read-set checklist item](docs/guidelines/documentation-checklists.md#change-review-checklist) retains review of meaningful conditional routes and declaration alignment.
- **Documentation verification:** [AFDS §7.4](docs/guidelines/documentation-standard.md) names each verification family's target check and what stays reviewed until the check covers it. The PR reviewer applies the [Change Review Checklist](docs/guidelines/documentation-checklists.md#change-review-checklist) items the families name; maintainers review continuing coverage at gardening (AFDS §10.1). The checks run when `scripts/hooks/pre-commit` and `.github/workflows/docs.yml` say they do. A requirement is not waived because its method is manual.

## Commit Policy

The contribution rules in this section are reviewed under the
[Contribution policy checklist item](docs/guidelines/documentation-checklists.md#change-review-checklist).

- Use Conventional Commits with `type(scope): subject` or `type: subject`; scope is optional but recommended when it adds signal. *(Reviewed: documentation checklist "contribution policy")*
- Allowed types: `feat`, `fix`, `refactor`, `perf`, `style`, `test`, `docs`, `build`, `ops`, `chore`. *(Reviewed: documentation checklist "contribution policy")*
- Keep the subject imperative, do not end it with a period, and keep it at or under 80 characters. *(Reviewed: documentation checklist "contribution policy")*
- If you add a body, leave one blank line after the subject and wrap each body line at 80 characters. *(Enforced by: `scripts/hooks/commit-msg`)*
- A blank body is only acceptable when the change is too trivial to need extra context. If the reader might ask why, what changed behavior, or what follow-up is implied, add a body. *(Reviewed: documentation checklist "contribution policy")*
- Use the body for intent, behavior changes, follow-up context, or migration notes. Explain why the change exists and any behavior shifts; do not just restate file moves. *(Reviewed: documentation checklist "contribution policy")*
- If you add footers, separate them from the body with one blank line. Use footers for issue links, follow-ups, or breaking-change notes. *(Reviewed: documentation checklist "contribution policy")*
- The shared `commit-msg` hook enforces the header format, the no-trailing-period rule, the 80-character subject cap, the blank line after the subject, and 80-character body wrapping. It does not require a body because triviality is a judgment call. *(Enforced by: `scripts/hooks/commit-msg`)*

## Pull Request Policy

The contribution rules in this section are reviewed under the
[Contribution policy checklist item](docs/guidelines/documentation-checklists.md#change-review-checklist).

PR titles and descriptions must follow the [PR Guideline](docs/guidelines/pr-guideline.md). *(Reviewed: documentation checklist "contribution policy")*
Code review follows the priorities and workflow in the [Code Review Guideline](docs/guidelines/code-review-guideline.md),
with domain-specific checks in [review-rust.md](docs/guidelines/review-rust.md),
[review-typescript.md](docs/guidelines/review-typescript.md), [review-domain.md](docs/guidelines/review-domain.md),
and [Dependency Audit Guideline](docs/guidelines/dependency-audit-guideline.md). *(Reviewed: documentation checklist "contribution policy")*

Keep durable docs, contracts, and verification aligned in the same PR when behavior,
boundaries, or workflows change. *(Reviewed: documentation checklist "contribution policy")*

Before opening a PR, run the
[Documentation Impact Gate](docs/guidelines/documentation-checklists.md#documentation-impact-gate)
and record either the docs/contracts updated or the no-update rationale in the
PR description. *(Reviewed: documentation checklist "contribution policy")*

Every PR should answer: *(Reviewed: documentation checklist "contribution policy")*

- **Interface changed?**
  - Update the authoritative artifact for the interface's tier as registered in [contracts/README.md](contracts/README.md): the Rust type for a code-originated type, the JSON schema or data file for a consumer-facing data contract. *(Reviewed: documentation checklist "contribution policy")*
  - Regenerate the generated mirrors that tier's registry entry names, and update related `docs/ipc/` examples and explanations. *(Reviewed: documentation checklist "contribution policy")*
  - Update the affected end-to-end tests (`desktop/e2e/`, `rio/tests/e2e/`). *(Reviewed: documentation checklist "contribution policy")*
  - Register a new contract artifact under its tier in [contracts/README.md](contracts/README.md). *(Reviewed: documentation checklist "contribution policy")*
- **Docs/code moved or new major path added?**
  - Update [MAP.md](MAP.md) and the owning bucket index. *(Reviewed: documentation checklist "contribution policy")*
- **Root workflow changed?**
  - Update [AGENTS.md](AGENTS.md). *(Reviewed: documentation checklist "contribution policy")*
- **Major module added or reshaped?**
  - Add or update breadcrumb documentation in the module's parent directory or relevant overview file. *(Reviewed: documentation checklist "contribution policy")*
- **Durable decision made or changed?**
  - Add or update the decision record for the topic in `docs/adr/` (AFDS §5.7). *(Reviewed: documentation checklist "contribution policy")*
  - A record change this PR's code makes necessary is named first in the PR summary; any other record change is its own PR (AFDS §7.2). *(Reviewed: documentation checklist "contribution policy")*
- **New structural debt discovered?**
  - Update `docs/tech-debt/`. *(Reviewed: documentation checklist "contribution policy")*
- **New tricky logic introduced?**
  - Add or update the owning module doc or canonical architecture/IPC/spec doc, then link it from the primary documentation if discoverability would otherwise suffer. *(Reviewed: documentation checklist "contribution policy")*
- **Harness boundary changed?**
  - Update `docs/harness/` to reflect any external orchestration or harness-assumption changes. *(Reviewed: documentation checklist "contribution policy")*
- **Shipped tool or CI workflow changed?**
  - Update `docs/tools/` when a tool's subcommands, flags, defaults, or safety behavior change; update `docs/ci/` when a workflow's shape changes. *(Reviewed: documentation checklist "contribution policy")*
- **Rule changed in [AGENTS.md](AGENTS.md), this file, or `docs/guidelines/`?**
  - The rule change is this PR's subject; its check, checklist item, or §7.7 marker is updated in the same PR; a change to AFDS §4–§7 appends a §11.1 line (AFDS §7.2, §11). *(Reviewed: documentation checklist "contribution policy")*

## Post-Merge

After a PR is merged, verify the linked issue is closed and handle any
follow-through. See [WORKFLOW.md § Post-Merge](WORKFLOW.md#post-merge) for the full checklist.
*(Reviewed: documentation checklist "contribution policy")*

## Third-Party Code

The `third_party/` directory contains submodules (e.g., `dcs-bios`) which have their own contributing guides. Do not apply these project rules to those submodules; follow their respective upstream guidelines.
*(Reviewed: documentation checklist "contribution policy")*
