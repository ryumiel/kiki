# Workflow

Procedural guide for contributing to Kiki. For policies and rules, see
[CONTRIBUTING.md](CONTRIBUTING.md). For repository orientation, see
[AGENTS.md](AGENTS.md). For planning vocabulary and artifact ownership,
see [project-management-model.md](docs/guidelines/project-management-model.md).

## Quick Reference

| I want to...                | Go to                     |
|-----------------------------|---------------------------|
| Pick my next task           | [Picking Work](#picking-work) |
| Report a bug or propose work| [Creating an Issue](#creating-an-issue) |
| Implement a change          | [Implementing](#implementing) |
| Open a pull request         | [Opening a PR](#opening-a-pr) |
| Know what I can do freely   | [AGENTS.md § Decision Matrix](AGENTS.md#decision-matrix) |

---

## Picking Work

1. Check open issues: `gh issue list --state open`.
2. Check `blocked by` relationships — do not start an issue whose blockers
   are still open. Check the issue sidebar or `gh issue view <number>`.
3. Prefer issues in the current active milestone over later milestones.
   Within a milestone, prefer unblocked issues with no open dependencies.
4. If no suitable issue exists and you have found a problem, create one
   first (see below).

---

## Creating an Issue

Create an issue when there is one concrete problem or task to solve that
can be discussed and reviewed as a single execution unit. See
[project-management-model.md § 8.1](docs/guidelines/project-management-model.md#81-issue-model)
for issue content guidance and
[§ 3.4](docs/guidelines/project-management-model.md#34-issue) for tech-debt
promotion criteria.

**Title:** Use the Conventional Commits prefix: `type(scope): short summary`.

**Body:** For non-trivial work, include the fields below when they are
relevant. Keep the issue focused on one concrete problem or task that can be
reviewed as a single execution unit.

- Problem statement: what is wrong, missing, confusing, or unsafe.
- Affected Kiki surface: Core, Rio, desktop, headless runtime, VR overlay,
  contracts, docs, installer, DCS patcher, or other involved area.
- Environment and provenance: DCS version or mission context, aircraft/module,
  DCS-BIOS signal or export context, Windows version, VR runtime, audio input
  and output devices, and network bind or port configuration.
- Evidence: logs, screenshots, telemetry samples, repro notes, or links to
  relevant repo docs, specs, ADRs, roadmap items, or tech-debt records.
- Reproduction steps: the smallest reliable manual or automated path that
  demonstrates the problem.
- Expected behavior: the observable result Kiki should produce instead.
- Acceptance criteria: observable conditions that mean the issue is done.
- Blockers: hard dependencies, unavailable hardware or runtime context, missing
  logs, unanswered domain questions, or another issue that must close first.
- Affected modules: crates, packages, contracts, docs, or directories likely to
  change.

For typo fixes and straightforward maintenance, a concise body is enough:
state the target, the expected cleanup, and any path that should be touched.
Use [project-management-model.md § 8.1](docs/guidelines/project-management-model.md#81-issue-model)
for issue content guidance and
[§ 3.4](docs/guidelines/project-management-model.md#34-issue) when deciding
whether structural debt should be promoted to the tracker.

**Dependencies:** If this issue cannot start until another closes, set a
`blocked by` relationship in GitHub.

**Labels and milestone:** Apply labels from the current set and assign to
the current milestone if the issue belongs to active delivery.

| Label | When to apply |
|-------|---------------|
| `bug` | Defect — something is broken or behaving incorrectly |
| `enhancement` | New feature or improvement to existing behavior |
| `tech-debt` | Structural debt promoted from `docs/tech-debt/` for planning visibility |

---

## Implementing

1. **Branch from `main`** using the convention in
   [project-management-model.md § 8.4](docs/guidelines/project-management-model.md#84-branch-naming-convention).
2. **Read relevant docs first.** Check the issue body, linked roadmap items,
   and related architecture docs before writing code.
3. **Run local validation before committing.** See
   [Getting started § Running Tests](docs/getting-started.md#running-tests)
   for test guidance and [package.json](package.json) for the full root script list.
   The pre-commit hook enforces most checks automatically.
4. **Commit using Conventional Commits.** See
   [CONTRIBUTING.md § Commit Policy](CONTRIBUTING.md#commit-policy).
5. **Keep scope tight.** One issue, one PR. Do not bundle unrelated changes.

---

## Opening a PR

Before pushing a PR update, fetch `origin/main` and compare its SHA and the
published PR head with the revisions you used locally. If the head moved
unexpectedly, reconcile the branch first. If `main` advanced, preview the
merge with `git merge-tree --write-tree origin/main HEAD` and inspect the
intervening changes. Resolve conflicts before publishing. A clean preview
cannot predict which revisions GitHub will pair in the next event. Check
the [test merge](#checking-the-pr-test-merge) after the push.

1. **Title and description** must follow the
   [PR Guideline](docs/guidelines/pr-guideline.md).
2. **Reference the issue:** include `Closes #N` or `Resolves #N`.
3. **Run the Documentation Impact Gate** from
   [documentation-checklists.md](docs/guidelines/documentation-checklists.md#documentation-impact-gate)
   before opening the PR.
4. **Run the PR checklist** from
   [CONTRIBUTING.md § Pull Request Policy](CONTRIBUTING.md#pull-request-policy).
5. **Milestone closing?** If your PR closes the last open issue in a
   milestone, update the `docs/roadmap/README.md` delivery sequencing
   narrative in the same PR to reflect the new baseline.

---

## Verifying a Merge

Follow [CONTRIBUTING.md](CONTRIBUTING.md#merge-verification). Immediately before
merge, re-read the PR head, tested base, check results, independent review,
discussion disposition and applicable branch protection/rules. Inspect selected
lane and fixture evidence as well as any aggregate result; reject missing,
cancelled, failed, stale or unexpectedly skipped required evidence. Verify the
implemented gates and current applicable checks explicitly; gate names alone do
not prove remaining native obligations or enforcement. The
[CI architecture](docs/ci/pipeline-architecture.md#current-enforcement-and-resource-observations)
provides the protection-inspection procedure and current limitations.

### Checking the PR Test Merge

For a `pull_request` run, record the run ID and attempt. Save the run's
`head_sha` and matching PR's base and head SHAs from
`gh api repos/ryumiel/kiki/actions/runs/<run-id>` while they are current.
Later `pull_requests` entries can reflect newer revisions. In **Select
Correctness Jobs**, find the full checkout SHA in the checkout log. The
[workflow](.github/workflows/ci.yml) checks out the event's `GITHUB_SHA`,
which identifies the test merge. Inspect that exact commit with
`gh api repos/ryumiel/kiki/git/commits/<checkout-sha> --jq '.parents[].sha'`.
The [selector](scripts/ci-policy.mjs) checks the checkout against that SHA
and requires exactly two parents. Compare the first with the event's
`pull_request.base.sha` and the second with `pull_request.head.sha` (the
run's `head_sha`). Read current `main` and the PR head separately to identify
subsequent movement. If historical inputs are missing, obtain fresh evidence
before relying on the result.

If the pair matches and only `main` has since advanced, use the
[per-check assessment](#assessing-evidence-after-a-base-advance) below.
An advance alone does not require merging `main` into the branch.

If selection stops with `Test merge parents differ`, preserve the log and
the expected and actual SHAs. Skipped lanes provide no passing evidence.
Rerunning the same event retains its SHA and may repeat the mismatch.
For a stale base, fetch and merge the latest `origin/main` into the PR
branch, resolve conflicts, validate the changed head and push it normally.
If integration produces no new head or the mismatch persists, investigate
the event and checkout before proceeding. On the new PR event, verify the
parents again, refresh independent review for the changed head and check
lane selection, fixture provenance, required results and Code Gate before
merging.

### Assessing Evidence After a Base Advance

1. Bind the evidence to the unchanged published head and its tested base by
   SHA. Confirm the tested base is an ancestor of the current base. Inspect
   every intervening base commit and the full diff. Preview merging the
   published head into the current base and record the exact clean result by
   tree or candidate SHA. If the head changed, refresh head-bound checks and
   independent review. If ancestry or a clean preview is missing, use the
   normal current-base verification path.
2. For each applicable check, identify what its passing result actually
   proves. Compare the tested and current combinations for the behavior under
   test, dependency and configuration inputs, toolchain, workflow selection
   and execution assumptions. For consumed fixtures or artifacts, verify the
   producer and consumer expectations, source checkout, run and attempt, and
   required content identities. Apply any checkout or run binding the check
   requires even when payload bytes match.
3. In the merge verification record, capture the published head, tested and
   current base SHAs, exact merge preview, and for each check the claim, tested
   revision, passing run and attempt, relevant input and custody provenance,
   and reason to reuse or refresh. Obtain and record passing evidence for
   affected or uncertain claims on the exact current combination. Re-evaluate
   aggregate selection and required results. Follow the gate's own evidence
   rules for candidate-bound or same-run inputs.

For [#955](https://github.com/ryumiel/kiki/pull/955) after
[#954](https://github.com/ryumiel/kiki/pull/954), the two combinations had
identical root and Desktop npm manifests and lockfiles. The earlier independent
npm audit can support the same graph under the recorded toolchain, workflow,
configuration and advisory data for that run. A claim about newer advisory
data needs fresh audit evidence. The intervening Rust source and runtime test
fixture changes require fresh affected Rust and fixture checks. A clean preview
and the older Code Gate result alone leave those obligations open.

If a lockfile changes, refresh its audit and any checks that consume the
changed graph. If a shared fixture changes, refresh its producer and affected
consumers under the applicable custody rules. If the published head changes,
use current-head evidence. If a run, attempt, or required provenance cannot
be verified, refresh the affected check. Independently confirm the applicable
server protections, review and discussion disposition, and any required
native or RC qualification before merging.

Use a head-matched merge operation, such as `gh pr merge --match-head-commit`
with the verified full head SHA and the approved merge method. This guards the
head only. Re-read the head and base just before merging. Refresh affected
evidence if either changes, applying the base-advance exception only if it still
qualifies. Never treat the command as independent review or use an admin/protection
bypass.
Record whether enforcement was server-side or explicitly verified manually.

---

## Explicit Platform and Release Qualification

Use the independent Apple or Windows workflow for a specifically requested
platform qualification, or the manual RC coordinator for Apple/Windows and Linux portable
clean release-profile proof. Dispatch from `main` and set `target` to the approved commit SHA or tag from its history. Follow the
[activation and evidence procedure](docs/ci/pipeline-architecture.md#apple-qualification-workload).
Do not dispatch heavy work merely to repeat ordinary PR CI. A new attempt needs
an explicit execution release; an earlier green run cannot qualify changed
candidate inputs. Verify required results and candidate/run/attempt proof before
accepting an RC. Missing diagnostics or an unrequested lane never imply success.

## Post-Merge

1. **Verify the milestone.** Confirm the issue is closed and milestone
   progress is correct. If this was the last issue in a milestone, verify
   the roadmap README was updated (see [Opening a PR](#opening-a-pr) step 4).
2. **Update roadmap status** if the work changes a roadmap item's status
   (e.g., all exit criteria met → Complete).
3. **Delete resolved tech-debt entries.** If the fix resolves a tracked
   tech-debt item, remove the file from `docs/tech-debt/` and its entry
   from the register README.
4. **Create follow-up issues** for gaps identified during review rather
   than expanding the merged PR's scope.
