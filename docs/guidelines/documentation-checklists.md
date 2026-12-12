# Documentation Checklists

Quick operational checklists that complement
[documentation-standard.md](documentation-standard.md) (AFDS) and
[code-review-guideline.md](code-review-guideline.md). Keep policy and
rationale in those docs; use this file for fast review and migration lookup.
[initial-gardening-guide.md](initial-gardening-guide.md) is the migration
playbook for bringing legacy documentation under AFDS.

## Documentation Impact Gate

Run this gate before opening a PR and again when review changes alter scope.
Every PR must choose either the update path or the no-update path.

- **Update path:** update every durable owner touched by the change in the same
  PR, then list the validation that proves the docs, contracts, examples, and
  navigation stayed aligned.
- **No-update path:** write `No doc/spec/contract update needed because...`
  with a short rationale in the PR description.
- **Disclosure:** for each decision record created, updated, replaced, or
  deleted, name the record and action first in the PR summary and again on
  the checked Documentation Impact line. For a combined PR, explain why the code, specification,
  contract, or architecture change requires that action.

Check these Kiki-specific impact areas:

- Core/Rio IPC or tool request flow: update `contracts/` and related
  `docs/ipc/` material.
- DCS-BIOS telemetry ingestion: update contracts, fixtures, architecture, or
  `docs/knowledge/` when exported state, assumptions, or external behavior
  changes.
- Audio capture, recognition, or streaming: update
  `docs/ipc/desktop-rio-audio.md`, architecture docs, or module docs.
- Desktop Tauri commands or events: update desktop/module docs and any IPC
  examples that describe the command boundary.
- VR overlay shared memory: update `docs/ipc/vr-overlay-shmem.md`, module docs,
  or shared-memory contract notes.
- Specs, roadmap, decision records, or tech debt: update the owning bucket when
  behavior, planned outcomes, durable decisions, or structural debt changes.
- Shipped tools or CI workflows: update `docs/tools/` when a tool's
  subcommands, flags, defaults, or safety behavior change; update `docs/ci/`
  when a workflow's shape changes.
- Module docs: update the owning module `README.md`, `architecture.md`, or local
  test docs when tricky logic, invariants, or setup paths change.
- Navigation and discoverability: update `MAP.md` and the owning bucket index
  when docs or code move, or a new major path appears.

## Change Review Checklist

- **Contracts changed:** update `contracts/`, related `docs/ipc/` material,
  generated code, and affected tests in the same PR; register a new artifact
  under its tier in `contracts/README.md`; if two artifacts claim the same
  shape, reconcile them here; prose links to the contract instead of restating
  fields; for an artifact that no check or test loads (the registry's Rules
  section names the check lists and the command that shows its readers),
  confirm by reading the diff that its consumers, examples, and tests changed
  with it (AFDS §5.5, §5.6).
- **MAP.md changed:** docs or code moved, or a new major path was added: update
  `MAP.md` and the owning bucket index. `MAP.md` links each bucket's index,
  names at most ten entries per bucket, and never carries a full listing; no
  other question-to-file index exists (AFDS §5.2).
- **Index-completeness:** a bucket index lists exactly the bucket's files
  other than itself and every entry resolves; `docs/adr/README.md` has a Deleted records entry for
  every record deleted in history; no second listing of the same bucket exists
  anywhere. Review full navigation from `MAP.md` through bucket indexes; the
  automated MAP check covers only direct index links (AFDS §5.2, §5.7).
- **Accepted deviation listed:** a "should" path this PR removes or
  intentionally leaves absent is listed under "Accepted deviations" in
  `MAP.md` with the reason and a revisit trigger (AFDS §4).
- **Structure:** must paths present; every should path present or listed as a
  deviation with both a reason and revisit trigger; non-deviable paths are not
  waived; no live `**Status:**` or other lifecycle line in a
  `docs/guidelines/` document (template placeholders and fenced examples
  excepted); no file named `MAP.md`
  outside the repository root; no filename from the AFDS §8.1 avoid list;
  pre-existing gaps listed in AFDS §10 are migration work, not findings
  against an unrelated PR (AFDS §4, §5.10, §8.1, §10).
- **Root workflow changed:** `AGENTS.md` carries the overview, golden path,
  minimum run/test/debug commands, and task-based reading guidance, with a
  navigation link to `MAP.md` rather than a duplicate directory inventory. It contains
  none of the must-not items (AFDS §5.1).
- **Root command changed:** a root-level run, test, or debug command was added,
  removed, or renamed: the `AGENTS.md` command lists say so (AFDS §5.1).
- **Entry-point:** when `AGENTS.md` changes, count that file alone using
  the procedure in AFDS §7.6 and record the result in the PR. Check that it
  stays within the size limit, routes readers by task, and does not require
  loading all linked documents. Linked documentation is outside this budget.
- **Decision matrix:** review every AGENTS.md Decision Matrix entry and its
  assigned category, including approval requirements and prohibitions. Any
  addition, removal, or reassignment matches the explicitly approved policy change; CONTRIBUTING.md continues to own commit, PR, and hook policy.
  Mechanical checks are not claimed for reviewer judgment or secret handling.
- **Contribution policy:** review the contribution policies affected by this
  change, using [CONTRIBUTING.md](../../CONTRIBUTING.md) as the source of truth
  (AFDS §7.7). For external material, check the submission authority, source,
  applicable license and notices. Apply the same verification to AI-assisted work.
- **Harness-boundary:** every glob declared in
  `docs/harness/external-harness-boundary.md` is covered by the repository
  `.gitignore` policy and `git ls-files -- <glob>` prints nothing; review
  nested tracked leakage. Use Git to assess the ignore policy, including
  applicable nested rules, negations, and whether an excluded parent prevents
  a child policy from applying. Automated coverage checks tracked leakage only;
  ignore behavior and unsupported glob semantics remain manual. A new harness directory is declared before it
  is used (AFDS §3).
- **Storage by scope:** a new or updated doc lives with its owner: `docs/arch/`
  for cross-module architecture, module docs for module-owned algorithms and
  internals, `docs/specs/` for intended behavior, `docs/adr/` for decisions
  with cross-module or long-lived consequence, `docs/knowledge/` only for
  external systems we do not own (copied material under `references/`),
  `docs/harness/` for harness or environment assumptions, `docs/roadmap/` only
  for forward-looking direction, `docs/tools/` for shipped-tool runbooks, and
  `docs/ci/` for CI pipeline notes; nothing authoritative lives in two places
  (AFDS §5, §6, §7.1).
- **Module docs:** major module added or reshaped: add or update the module
  `README.md`, `architecture.md`, and local test docs when needed (AFDS §5.13).
- **Decision-records (manual):** a record has an H1 topic and the five required
  sections in order (`Context`, `Decision`, `Rationale`,
  `Rejected alternatives`, `Consequences`), with `## Related` permitted last;
  no `## Status`, `## Amendment`, embedded changelog, or history placeholder;
  the slug is two to eight lowercase hyphenated segments with no date, version
  marker, or milestone word. For a structural migration, compare the exact
  base and candidate: preserve decision meaning, conditions, consequences,
  and substantive rationale, including relevant rejected-option tradeoffs.
  Move any still-relevant explanation out of removed bookkeeping into its
  proper section. Retain concise per-record evidence with the review, identifying
  the base revision and candidate revision or local diff reviewed. Check the
  ADR index's Git/PR retrieval guidance against representative edited and renamed
  records, reporting shallow or unavailable history as a limitation. Existing
  general checks do not replace this manual review (AFDS §5.7, §7.4, §8.1).
- **Decision record changed:** the body describes the current decision and its
  rationale and consequences. Relevant alternatives explain the current choice;
  abandoned options are retained when their tradeoffs remain useful, and newly
  adopted options are no longer listed as rejected. No dated entry or link to
  the editing PR/commit is required. A partial replacement preserves the
  surviving topic in its own record and links related records where needed
  to explain their boundaries (AFDS §5.7).
- **Decision record deleted or renamed (manual):** compare the base and candidate
  and distinguish a rename from a deletion. Deleted: the PR names it first in
  the summary and adds the Deleted records line (slug, title, date, PR, why,
  successor); any absorbing record retains the applicable decision, rationale,
  consequences, and alternatives. Renamed: `git mv` in a dedicated PR that changes
  nothing else in the record, with every reference repointed. Verify retrieval
  through Git, reporting shallow or unavailable history as a limitation; no
  copied history or embedded absorption/rename entry is required (AFDS §5.7, §8.1).
- **Required records and disclosure (manual):** start with the code,
  specification, contract, or architecture change. Identify the record actions
  it requires under AFDS §§5.7 and 7.2 and verify that the diff includes them,
  even if the author left the decision record box unchecked. Compare the diff
  with the first summary item and the checked Documentation Impact line.
  Both must name each record and action (creation, update, replacement, or
  deletion). For a combined PR, verify that the author explains why the change
  directly requires each action. A shared topic or issue alone does not qualify.
  Other record changes require their own PR.
- **Rule change is the PR subject:** a change to a rule in `AGENTS.md`,
  `CONTRIBUTING.md`, or `docs/guidelines/` is the PR's stated subject (title
  scope and first summary item), or is not in the PR (AFDS §7.2).
- **Rule changed:** a mandatory rule was added, loosened, or removed: its check
  or checklist item is updated in the same PR (AFDS §7.2). Requirements and
  recommendations are stated plainly (AFDS §7.7).
- **Links-and-paths:** every Markdown link resolves relative to its containing
  file, and local image destinations are files. Review explicit destination,
  fallback, and fragment findings from `npm run validate:docs`. Manually check
  inline paths, ADR citations, and non-Markdown references, including whether
  their sentence marks them illustrative, external, or absent. Markdown ADR
  prose uses links. Commands, constructed paths, custom anchors, and renderer
  behavior remain manual. The blocking link gate uses Markdown AST syntax;
  reference links, images, and fragments remain advisory (AFDS §5.7, §7.4).
- **Structure lifecycle review:** the advisory analyzer checks literal bold
  `**Status:**` lines in guideline prose. Review other lifecycle fields and
  headings manually; the general prohibition on guideline lifecycle metadata
  still applies (AFDS §5.10, §7.4).
- **Code is the fact:** where the PR found a document and the code disagreeing,
  the document was fixed, or the PR says why the code changes instead; a
  reference to a check, registry entry, or §10 item names the check or artifact and does not copy its file list, path filter, or accepted inputs;
  an authority gap the PR met (no tier, no stated generator, a wrong check)
  was decided or fixed in the owning place, not described around (AFDS §7.1).
- **Enumerable facts linked:** no new hand-copied list of commands,
  subcommands, event channels, environment variables, config keys, enum
  variants, struct fields, ports, or dependencies; such lists link to the
  owning source, a generated index, or the command that prints them, and a
  stated subset links to the full set (AFDS §7.1).
- **Tool or CI doc changed:** a shipped tool's subcommands, flags, defaults, or
  safety behavior changed: `docs/tools/` updated, with enumerable facts linked;
  a CI workflow's shape changed: `docs/ci/` updated (AFDS §5.12).
- **Tech debt:** structural debt discovered, reprioritized, or resolved:
  `docs/tech-debt/` updated; a resolved item is deleted, not archived, and its
  durable results moved to the owning docs (AFDS §5.9).
- **Legacy bucket file touched:** reclassify or delete it; do not add new files
  to retirement buckets (AFDS §4).
- **Language:** durable documents are written in English, the language
  `CONTRIBUTING.md` declares (AFDS §8 rule 9).
- **AFDS changed:** affected guidance and verification references remain
  aligned with the current policy; a decision record that relocates a
  documentation source of truth amends AFDS in the same PR
  (AFDS §2 principle 11, §7.2).
- **Verification coverage:** a check was added, removed, or renamed: the §7.4
  family list still names an automated check or manual procedure for every
  family, this checklist still has an item of each family's name, and a
  failed requirement was not waved through because its method is manual
  (AFDS §7.4).
- **Implementation and verification:** apply the [implementation and verification
  policy](../../CONTRIBUTING.md#implementation-and-verification). Check the fit
  of the chosen library or platform API, material dependency risks, and any
  required approvals. Check that verification covers applicable gates and
  concrete risks, and that added checks address gaps in the existing evidence.
- **Merge verification:** review the affected rule in
  [CONTRIBUTING.md](../../CONTRIBUTING.md#merge-verification) and procedure in
  [WORKFLOW.md](../../WORKFLOW.md#verifying-a-merge). Check current-head
  independent review, selected correctness and fixture evidence, discussion
  disposition, actual protection/rules and any manual enforcement limitation.
  If the base advanced, verify the recorded head, tested and current base
  SHAs, ancestry, complete change inspection, and exact clean merge preview.
  Check the claim, passing run and attempt, input and custody provenance, and
  reuse or refresh rationale for each applicable check. Confirm fresh passing
  evidence for affected or uncertain checks on the current combination and
  verify aggregate selection and evidence requirements.
  Unimplemented replacement names, cancelled runs and unexplained skips are not
  passing evidence. Verify the platform decision's negative cases before gate
  migration or native promotion; documentation advisories remain advisory.
- **Audit reporting:** changes to audit policy or implementation retain four
  independent surfaces, visible failures, the maintainer/delegate triage owner,
  report destination and cadence in the
  [audit guideline](dependency-audit-guideline.md#8-independent-audit-reporting).
  Review findings and infrastructure failures separately from correctness;
  prove audit failure does not suppress selected correctness checks.
- **Validation needed:** run `npm run validate:docs` for routine documentation
  validation; use the individual doc validators below for targeted checks.

## Gardening Review Checklist

- Can a newcomer find the root overview, `MAP.md`, and the main architecture doc quickly?
- Is every important interface owned by `contracts/` and registered under a tier in `contracts/README.md`?
- Does every active doc have one clear owning bucket?
- Does every bucket index list exactly its directory, and does `MAP.md` link the index rather than the listing?
- Has durable content been merged into owned docs instead of parked in a side bucket?
- Are external-system quirks in `docs/knowledge/` rather than internal design docs, and is copied material under `references/`?
- Are harness and environment assumptions in `docs/harness/` rather than knowledge or roadmap docs, and does `git ls-files` show nothing under a declared harness glob?
- Does module-specific tricky logic live in module docs?
- Does cross-module tricky behavior live in `docs/arch/`?
- Do decision records explain current choices and relevant alternatives, with chronological history left to Git and PRs?
- Has any decision record stopped applying without being deleted and listed under Deleted records?
- Does each affected mandatory rule have a check or tracked reviewer checklist, and does deferred verification work have an owner and a concrete completion condition?
- Does the AFDS §7.4 family list still match the checks that exist, and do recurring misses or repository growth now justify more automation?
- Has the "Accepted deviations" list been reviewed, and has any listed condition been met?
- When root documents grow or their purpose changes, has detail been moved to the appropriate owner?
- Have stale shadow docs been deleted after useful content was extracted?
- Do validation checks catch obvious link or path drift?

## Validation Commands

Run `npm run validate:docs` for routine documentation validation and
`npm run validate:local` before pushing. `npm run check:docs:conformance` is
the advisory semantic check described below. The full script list is the
`scripts` block of [package.json](../../package.json); the individual doc
validators live in `scripts/` and are named there.

## Advisory Conformance Checks

`npm run check:docs:conformance` reports likely semantic documentation
governance issues without enforcing them. It currently checks for:

- unresolved template placeholders or task markers in durable docs, skipping
  guideline templates, fenced examples, and inline code
- missing required headings for roadmap items, tech-debt items, and module
  documentation types; advisory index completeness for tracked immediate bucket
  list entries and canonical table rows, harness tracked-leakage coverage, and
  structure coverage described in AFDS §7.4. ADR conformance, history comparison,
  other lifecycle forms, ignore policy, and unsupported harness glob semantics
  remain manual
- missing direct `MAP.md` links to selected primary documentation bucket indexes

The command is advisory: its findings fail no hook or workflow until a separate
issue explicitly promotes one of its rules. Findings should be reviewed for
intent before editing docs; some reports may identify historical template
drift rather than work that belongs in the current PR.

The trial on 2026-05-16 reported 49 advisory findings; at the
documentation-standard update (2026-09-11) the count was 48, mostly older
decision records and module docs missing newer template headings, plus possible
`MAP.md` coverage candidates for supporting docs. Treat the count as evidence,
not as an enforcement threshold.
