# Contributing to Kiki

Thank you for contributing.

`AGENTS.md` is the repository entry point. This file is the canonical home for
commit policy, pull request policy, and shared hook usage.

## Getting Started

Start with [AGENTS.md](AGENTS.md) for:
- Golden Path (end-to-end flow)
- Setup, run, and test commands
- Repository map and documentation process

This repository uses shared hooks from `scripts/hooks`. Configure them once per clone with `git config core.hooksPath scripts/hooks`.
If hooks stop running after local Git config changes, run that command again.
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

Keep durable docs, contracts, and verification aligned in the same PR when behavior,
boundaries, or workflows change.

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

## Third-Party Code

The `third_party/` directory contains submodules (e.g., `dcs-bios`) which have their own contributing guides. Do not apply these project rules to those submodules; follow their respective upstream guidelines.
