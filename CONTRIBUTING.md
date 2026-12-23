# Contributing to Kiki

Thank you for contributing.

`AGENTS.md` is the repository entry point. This file is the canonical home for
commit policy, pull request policy, and shared hook usage.

## Getting Started

For step-by-step workflow guidance (picking work, creating issues, post-merge
obligations), see [WORKFLOW.md](WORKFLOW.md).

Start with [AGENTS.md](AGENTS.md) for:
- Golden Path (end-to-end flow)
- Task-based documentation guidance

Use [getting started](docs/getting-started.md) for setup and run instructions
and [Running Tests](docs/getting-started.md#running-tests) for test guidance.

This repository uses shared hooks from `scripts/hooks`; `npm install` at the repo root configures
them automatically via the `prepare` script. If you already use a custom
`core.hooksPath`, merge these hooks into that setup instead of overwriting it
blindly. If hooks stop running after local Git config changes, re-run
`git config core.hooksPath scripts/hooks` only when it is the intended setup.

Optional convenience: `git config commit.template .gitmessage.txt`.

## Public contributions

Kiki is a personally maintained research project. The maintainer chooses the
project direction and decides which changes to merge. Use the issue workflow to
discuss a change before investing in implementation. Review, support and
responses depend on maintainer availability.

By intentionally submitting a contribution for inclusion, you offer it under
the license applicable to the work you are changing. Submit only material you
have authority to contribute on those terms. Identify external sources, their
licenses and any required notices so reviewers can verify them. The same
source, verification and independent review requirements apply when you use AI
tools. Explain how you checked the resulting contribution in the pull request.

## Repository Declarations

The values the [Documentation Standard](docs/guidelines/documentation-standard.md) (AFDS) asks the repository-rules document to declare.

- **Language:** durable documents are written in English (AFDS §8 rule 9).
- **Issue tracker:** GitHub Issues in this repository.
- **Harness working directories:** [docs/harness/external-harness-boundary.md](docs/harness/external-harness-boundary.md) is the declaring document (AFDS §3); its "Declared Harness Working Directories" table is the glob list.
- **Agent entry-point budget:** [AFDS §7.6](docs/guidelines/documentation-standard.md#76-agent-entry-point-budget) defines the size limit for `AGENTS.md` itself. The [Entry-point checklist item](docs/guidelines/documentation-checklists.md#change-review-checklist) verifies its size and task-based guidance; linked documents are read as needed.
- **Documentation verification:** [AFDS §7.4](docs/guidelines/documentation-standard.md) names each verification family's automated check or manual review procedure. The PR reviewer applies the [Change Review Checklist](docs/guidelines/documentation-checklists.md#change-review-checklist) items the families name; maintainers review continuing coverage at gardening (AFDS §10.1). The checks run when `scripts/hooks/pre-commit` and `.github/workflows/docs.yml` say they do. A requirement is not waived because its method is manual.

## Commit Policy

The contribution rules in this section are reviewed under the
[Contribution policy checklist item](docs/guidelines/documentation-checklists.md#change-review-checklist).

- Use Conventional Commits with `type(scope): subject` or `type: subject`; scope is optional but recommended when it adds signal.
- Allowed types: `feat`, `fix`, `refactor`, `perf`, `style`, `test`, `docs`, `build`, `ops`, `chore`.
- Limit the full header to 80 characters, including the type, optional scope and parentheses, colon, space, and subject.
- Use the imperative mood for the subject and omit the trailing period.
- If you add a body, leave one blank line after the header and wrap each body line at 80 characters.
- A blank body is only acceptable when the change is too trivial to need extra context. If the reader might ask why, what changed behavior, or what follow-up is implied, add a body.
- Use the body for intent, behavior changes, follow-up context, or migration notes. Explain why the change exists and any behavior shifts; do not just restate file moves.
- If you add footers, separate them from the body with one blank line. Use footers for issue links, follow-ups, or breaking-change notes.
- The shared [`commit-msg` hook](scripts/hooks/commit-msg) enforces the header format, the 80-character limit on the full header, the no-trailing-period rule, the blank line after the header, and 80-character body wrapping. It does not require a body because triviality is a judgment call.

## Implementation and Verification

Use the simplest implementation that meets the agreed behavior. Prefer to
reuse a suitable, maintained library or platform API. Ordinary dependencies
within the approved issue scope go through normal review. Review their fit,
maintenance, license, platform support, and relevant security and transitive
dependency risks. Get separate approval before expanding the agreed scope or
changing a public contract or trust boundary.

Run the applicable required checks and use existing coverage first. Add
focused regression coverage when changed behavior or a specific risk leaves a
gap. Reuse evidence that already verifies the same claim. Run a broader suite
or check additional platforms when a required gate or a distinct risk calls
for it.

## Pull Request Policy

The contribution rules in this section are reviewed under the
[Contribution policy checklist item](docs/guidelines/documentation-checklists.md#change-review-checklist).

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
  - Update the authoritative artifact for the interface's tier as registered in [contracts/README.md](contracts/README.md): the Rust type for a code-originated type, the JSON schema or data file for a consumer-facing data contract.
  - Regenerate the generated mirrors that tier's registry entry names, and update related `docs/ipc/` examples and explanations.
  - Update the affected end-to-end tests (`desktop/e2e/`, `tests/fixtures/`).
  - Register a new contract artifact under its tier in [contracts/README.md](contracts/README.md).
- **Docs/code moved or new major path added?**
  - Update [MAP.md](MAP.md) and the owning bucket index.
- **Root workflow changed?**
  - Update [AGENTS.md](AGENTS.md).
- **Major module added or reshaped?**
  - Add or update breadcrumb documentation in the module's parent directory or relevant overview file.
- **Durable decision made or changed?**
  - Include any record creation, update, replacement, or deletion directly required by this PR's code, specification, contract, or architecture change (AFDS §5.7).
  - Name each record and action first in the PR summary and again in Documentation Impact. Explain why the change requires it. Keep unrelated record changes and renames in separate PRs (AFDS §§7.2, 8.1).
- **New structural debt discovered?**
  - Update `docs/tech-debt/`.
- **New tricky logic introduced?**
  - Add or update the owning module doc or canonical architecture/IPC/spec doc, then link it from the primary documentation if discoverability would otherwise suffer.
- **Harness boundary changed?**
  - Update `docs/harness/` to reflect any external orchestration or harness-assumption changes.
- **Shipped tool or CI workflow changed?**
  - Update `docs/tools/` when a tool's subcommands, flags, defaults, or safety behavior change; update `docs/ci/` when a workflow's shape changes.
- **Rule changed in [AGENTS.md](AGENTS.md), this file, or `docs/guidelines/`?**
  - The rule change is this PR's subject; its check or checklist item is updated in the same PR (AFDS §7.2).

## Merge Verification

Require independent review, successful applicable correctness checks, and
disposition of review discussions for the current published PR head. Refresh
head-bound evidence whenever that head changes.

Use checks run against the current base by default. When only the base
advances, an authorized merger may assess passing evidence claim by claim for
the unchanged published head. This exception requires an ancestor tested base,
a clean preview of merging the head into the current base, and inspection of
the complete intervening change.

Reuse a claim only when the behavior it verifies and its assumptions,
including dependency and configuration inputs, toolchain, workflow selection,
and fixture or artifact provenance, are demonstrably equivalent for the
current combination. Obtain fresh passing evidence on that exact combination
for every affected or uncertain claim. An aggregate gate must satisfy its
current selection, required results, and evidence rules. Apply all existing
review, discussion disposition, protection, and applicable check requirements.

Audit findings remain independently actionable under the
[dependency audit guideline](docs/guidelines/dependency-audit-guideline.md#8-independent-audit-reporting).
Documentation conformance and coverage advisories retain their existing status.
Full Apple and Windows desktop E2E qualification use the explicit manual/RC
entrypoints in the [CI architecture](docs/ci/pipeline-architecture.md#apple-qualification-workload).
Unrequested heavy work does not block ordinary Code Gate and supplies no native
success claim. RC acceptance requires matching candidate-specific release proof.

The [platform/gate decision](docs/adr/ci-platform-ownership-and-merge-gates.md)
defines Code Gate/Documentation Gate semantics and coverage-replacement
conditions. The [CI architecture](docs/ci/pipeline-architecture.md#selection-stable-results-and-audits)
describes their implemented selectors and result evaluation. Gate names alone
supply no evidence and waive no selected check or remaining native obligation.
A green overall workflow, review request, unexpected skip or cancelled run is
insufficient. Where repository settings do not enforce the intended checks,
the authorized merger verifies them explicitly using
[WORKFLOW.md](WORKFLOW.md#verifying-a-merge). Do not bypass protection or merge
without independent review. The merge-verification checklist item checks this
policy.

## Communication Command Verification

Communication command development, audits, and merge checks use offline
verification; live DCS testing is not required. Review the affected catalog,
recognition, routing, validation, and serialized command behavior using the
[offline test guidance](docs/getting-started.md#running-tests).
Report which layers were checked and any untested behavior. Offline evidence
does not establish that DCS accepted a command or produced an in-mission effect.

The [VAICOM live-test tool](docs/tools/vaicom-live-test.md) remains available
for optional troubleshooting. The communication verification item in the
[domain review checklist](docs/guidelines/review-domain.md#10-communication-command-verification--p1)
checks this policy. Existing local validation requirements still apply.

## Post-Merge

After a PR is merged, verify the linked issue is closed and handle any
follow-through. See [WORKFLOW.md § Post-Merge](WORKFLOW.md#post-merge) for the full checklist.

## Third-Party Code

The `third_party/` directory contains submodules (e.g., `dcs-bios`) which have their own contributing guides. Do not apply these project rules to those submodules; follow their respective upstream guidelines.
