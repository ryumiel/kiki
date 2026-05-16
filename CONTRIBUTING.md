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
  - Update relevant end-to-end tests in `tests/e2e/`.
- **Docs/code moved or new major path added?**
  - Update [MAP.md](MAP.md).
- **Root workflow changed?**
  - Update [AGENTS.md](AGENTS.md).
- **Major module added or reshaped?**
  - Add or update breadcrumb documentation in the module's parent directory or relevant overview file.
- **New durable design decision made?**
  - Add or update an Architecture Decision Record (ADR) in `docs/adr/`.
- **New structural debt discovered?**
  - Update `docs/tech-debt/`.
- **New tricky logic introduced?**
  - Add or update the owning module doc or canonical architecture/IPC/spec doc, then link it from the primary documentation if discoverability would otherwise suffer.
- **Harness boundary changed?**
  - Update `docs/harness/` to reflect any external orchestration or harness-assumption changes.

## Post-Merge

After a PR is merged, verify the linked issue is closed and handle any
follow-through. See [WORKFLOW.md § Post-Merge](WORKFLOW.md#post-merge) for the full checklist.

## Third-Party Code

The `third_party/` directory contains submodules (e.g., `dcs-bios`) which have their own contributing guides. Do not apply these project rules to those submodules; follow their respective upstream guidelines.
