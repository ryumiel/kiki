# AFDS Initial Gardening Guide

Migration playbook for bringing a repository with accumulated documentation under the Agent-Friendly Documentation Standard ([documentation-standard.md](documentation-standard.md), AFDS). The standard defines the target and the steady-state gardening rules (AFDS §10.1); this guide covers how to get there: inventory, classification, ordering, and exit criteria.

This guide is migration advice, not policy. Every rule it leans on is AFDS's and is cited by section; nothing here adds a rule or relaxes one. Kiki's own remaining migration items are listed in AFDS §10, not here.

---

## 1) What this guide is for

- how to migrate an existing repository toward the current AFDS
- how to inventory and classify current docs
- how to reduce duplication and drift
- how to reorganize without destabilizing the repo
- how to decide what to keep, split, move, merge, delete, or defer

**Boundary:** triage in this guide only sequences migration work. Deferring an item does not weaken an AFDS requirement; a deferred gap is written into the standard's migration-state list (AFDS §10), which is deleted item by item as the work lands.

---

## 2) Core migration principles

1. **Do not rewrite everything at once unless truly necessary.**
   Prefer staged cleanup with clear ownership.
2. **Move before rewriting when possible.**
   A document in the right place but imperfect is often better than a perfect rewrite delayed for weeks.
3. **Reduce duplicate truth early.**
   The biggest source of doc rot is multiple competing explanations (AFDS §7.1).
4. **Shrink the root first.**
   `AGENTS.md` and root-level sprawl create the most confusion.
5. **Make ownership explicit.**
   Each important document should have a clear reason to exist and one owning bucket (AFDS §5).
6. **Prioritize high-traffic, high-authority docs first.**
   Fix the documents most likely to shape navigation, architecture understanding, and agent behavior before spending time on low-impact cleanup.
7. **Prefer merge-and-delete over historical side buckets.**
   Old, ownerless, duplicated docs are liabilities; preserve durable conclusions in owned docs, then delete the standalone files. Git history keeps the old text; retained files and lifecycle labels do not (AFDS §2 principle 10).
8. **Add validation early.**
   The six verification families in AFDS §7.4 name what to check, and its family list records what a script checks and what a reviewer checks. Even the link and path checks stop regression during migration.
9. **Use triage only for order of work, not for lowering the standard.**
   Canonical entry docs, source-of-truth docs, duplicate-truth conflicts, and major navigation failures are not deferred.

---

## 3) Expected outcomes

By the end of an initial gardening pass, the repo should have:

- a short navigational `AGENTS.md` that routes readers by task and stays within its entry-point size limit (AFDS §5.1, §7.6)
- a reliable `MAP.md` that links each bucket's index (AFDS §5.2)
- a clear destination for architecture, specs, contracts, decision records, guidelines, and tech debt, each bucket with an index that lists exactly its files
- every artifact under `contracts/` registered under an authority tier in `contracts/README.md` (AFDS §5.6)
- a clear separation between system-wide docs and local/module docs
- a clear rule that tricky material lives in owning docs rather than in side buckets
- reduced duplication
- explicit handling of stale or legacy docs: deleted, or listed as migration state in AFDS §10
- an automated check or manual procedure recorded for each AFDS §7.4 verification family, a checklist item of the same name, and the reviewing role declared in `CONTRIBUTING.md`

It is acceptable if some documents are still rough, as long as:

- they are in the right ownership bucket
- their role is clear
- duplicate truth has been reduced
- future cleanup can happen incrementally

---

## 4) Migration phases

### Phase 0 — Define target structure

Before touching individual files, define the target structure for the repo. Start from the must, should, and may lists in AFDS §4.

At minimum, decide:

- what stays at root: the fixed root names are in AFDS §8.1
- which "should" paths the repository will not have, listed under "Accepted deviations" in `MAP.md` with the reason and a revisit trigger (AFDS §4)
- which modules count as "major modules" and therefore need local docs (AFDS §5.13)
- which AFDS §7.4 checks can run immediately and which are reviewed by checklist until a script exists

**Deliverable:** a simple target tree and ownership map.

---

### Phase 1 — Inventory current documentation and authority level

Create an inventory of current material, including:

- root markdown files
- `docs/` contents
- module-level docs
- generated docs
- decision-like historical notes
- architecture notes hidden in README files
- troubleshooting files
- migration notes
- old roadmap or planning files

For each document, capture:

- path
- current purpose
- likely owner or subsystem
- whether it is canonical, supporting, or shadow documentation
- whether it is still used
- whether it duplicates another source
- whether it is durable or transient
- rough priority or impact for migration

**Recommended output:** a simple spreadsheet or markdown table.

Suggested columns:

- Path
- Current Role
- Owner / Module
- Canonical / Supporting / Shadow
- Durable or Transient
- Priority / Impact
- Keep / Split / Move / Merge / Delete / Defer
- Destination
- Notes

---

### Phase 2 — Classify each document, including deferral for later gardening

Classify each existing document into one of these actions:

- **Keep** — already in the right place and role
- **Move** — useful, but belongs elsewhere
- **Split** — mixes multiple roles and should be separated
- **Merge** — should be folded into an existing canonical doc and then removed as a standalone shadow copy
- **Delete** — stale, duplicated, or ownerless
- **Defer** — not worth resolving in the initial pass, but intentionally left for later gardening

Use these decision rules:

#### Keep

Keep if the document:

- has a clear owner
- has a unique role
- contains durable knowledge
- is already close to the correct destination

#### Move

Move if the document is valid but misplaced.

Examples:

- system architecture notes inside `AGENTS.md` → `docs/arch/`
- schema descriptions in prose docs → `contracts/` plus links (AFDS §5.5)
- stable coding rules in random notes → `docs/guidelines/`
- copied vendor or upstream material → `docs/knowledge/references/` (AFDS §5.11A)

#### Split

Split if the document mixes:

- navigation + implementation detail
- architecture + roadmap + troubleshooting
- interface definitions + behavioral examples
- durable decisions + task history

For decision records, keep the current decision, consequences, and substantive
rationale in the appropriate sections, including relevant alternatives. Remove
embedded change logs after preserving any useful explanation; Git and PRs own
the chronology (AFDS §5.7).

#### Merge

Merge if multiple docs try to explain the same thing.

Choose one destination as canonical and fold the others into it.

#### Delete

Delete if the document:

- is clearly obsolete
- duplicates a better source
- has no owner or consumer
- contains only transient task context
- has only historical wording that can be recovered from version control if needed
- is a decision record whose decision no longer applies; the deleting PR lists it under Deleted records in `docs/adr/README.md` (AFDS §5.7)

#### Defer

Defer if the document:

- is not high-priority for the initial pass
- is not actively causing confusion or duplicate-truth risk
- may still need cleanup later, but does not justify migration effort now
- can be listed in the standard's migration-state list (AFDS §10) so the deferral is visible in the standard rather than in a side list

These are not deferrable, because the standard's canonical roles depend on them:

- `AGENTS.md` or `MAP.md` failing their canonical role (AFDS §5.1, §5.2)
- source-of-truth ownership for important interfaces (AFDS §5.6)
- duplicate-truth conflicts (AFDS §7.1)
- major navigation breakage
- documentation gaps that materially confuse module or system boundaries

---

### Phase 2.5 — Rename documentation intentionally

Renaming is often part of initial gardening, and filename normalization to match AFDS §8.1 is usually worth doing when handled cleanly.

Treat renaming as part of improving **clarity, consistency, and stability**, not only as a content rewrite concern.

Rename a document when:

- the current filename does not reflect the document's real role or topic
- the filename uses a label from the AFDS §8.1 avoid list, such as `final`, `misc`, `notes-v2`, or `temp`
- the file is being moved into a canonical bucket and should match AFDS naming conventions
- multiple similar files need clearer distinction
- a canonical document name is required, such as `AGENTS.md`, `MAP.md`, `README.md`, or `architecture.md`

Do not rename a document when:

- the current name is already clear and stable **and** the rename does not improve AFDS consistency, discoverability, or canonicality
- the rename would create review churn without improving discoverability or naming consistency
- the document is likely to be deleted or merged soon anyway

#### Renaming rules during migration

1. Prefer **rename + move** in the same change when both are needed.
2. Prefer stable semantic names over status or history names.
3. Prefer bringing active docs into AFDS naming conventions during the initial gardening pass, even when the change is mostly filename cleanup.
4. Avoid version markers like `v2`, `final`, or `new` in active canonical docs (AFDS §8.1).
5. Avoid dates in filenames unless time is part of the document's identity (AFDS §8.1).
6. Follow AFDS naming conventions for the destination directory.
7. Update inbound references in the same PR (AFDS §5.2).
8. Update `MAP.md`, the owning bucket index, and `AGENTS.md` if the renamed document is linked there.
9. Keep rename-only changes separate from content rewrites so Git's rename detection and `git log --follow` keep working. For decision records this is the rule, not a preference: the rename PR changes nothing else in the record (AFDS §8.1).
10. If the rename is large or risky, isolate it from unrelated content rewrites.

#### Recommended rename patterns

- `design-notes-final.md` → `architecture.md`
- `ipc-new.md` → `docs/ipc/voice-pipeline.md`
- `roadmap-v2.md` → `docs/roadmap/01-foundation.md` or `docs/roadmap/overview.md` (numbered prefixes are for author-ordered sequences such as roadmap phases, AFDS §8.1)
- `module_notes.md` → `<module>/README.md` or `<module>/architecture.md`
- `decision-log.md` → one `docs/adr/<topic-slug>.md` per topic; the slug names the topic, not the outcome, and carries no number, date, or status (AFDS §5.7, §8.1)
- `docs/references/` → `docs/knowledge/references/` for copied material; Kiki-authored knowledge stays in `docs/knowledge/` (AFDS §5.11A)

#### Safety check after renaming

After renaming documentation files, verify:

- links still resolve (`npm run validate:docs`)
- `MAP.md` and the owning bucket index point to the new name
- root navigation still works
- no file named `MAP.md` exists outside the repository root (AFDS §8.1)
- generated indices or validation scripts still pass
- no stale shadow copy remains under the old name
- a well-known old name is still easy to rediscover: if needed for migration, list it beside the new name in the owning bucket index rather than in `MAP.md`, and track who will remove that aid and what completes the migration (AFDS §11)

**Guidance:** rename documentation whenever the new name materially improves discoverability, ownership clarity, or consistency with AFDS conventions. During the initial gardening pass, convention-alignment renames are encouraged when they can be done cleanly.

---

### Phase 3 — Fix the root

Start with the root because it shapes first impressions and agent behavior.

#### 3.1 `AGENTS.md`

Reduce `AGENTS.md` to the navigator AFDS §5.1 describes. It carries the must-include items:

- a one-paragraph repo overview
- the golden path
- the minimum run, test, and debug commands (the one hand-kept command list, updated in the same PR as the command)
- task-based links to relevant guidance and `MAP.md`, without a duplicate directory inventory; only `AGENTS.md` is subject to the entry-point budget (AFDS §7.6)

Move everything on the must-not list out. Contribution flow goes to `WORKFLOW.md` and repository rules go to `CONTRIBUTING.md` (AFDS §4); subsystem detail goes to the owning bucket.

#### 3.2 `MAP.md`

Create or tighten `MAP.md` so it answers "where do I find X?" with minimal ambiguity. It links each bucket's index, names at most ten entries per bucket, and never carries a full listing (AFDS §5.2, §7.5). It is the only question-to-file index, and `MAP.md` is a root-only filename (AFDS §8.1). Its "Accepted deviations" heading lists the "should" paths the repository intentionally lacks (AFDS §4).

#### 3.3 Remove root clutter

Move or delete root files that do not belong there.

Root should stay reserved for:

- the fixed root names in AFDS §8.1: `AGENTS.md`, `MAP.md`, `README.md`, `WORKFLOW.md`, `CONTRIBUTING.md`
- essential repo metadata
- a very small number of top-level operational docs

---

### Phase 4 — Establish canonical buckets

Move durable material into the ownership buckets AFDS §4 and §5 define, and give each bucket an index that lists exactly its files (AFDS §5.2).

#### `docs/arch/`
System shape, runtime topology, module responsibilities, dependency direction, and invariants.

#### `docs/specs/`
Product and domain behavior, acceptance criteria, and user-facing semantics.

#### `docs/ipc/`
Integration narratives, examples, sequences, and links to contracts.

#### `contracts/`
Authoritative machine-readable interface definitions, each registered under an authority tier in `contracts/README.md` (AFDS §5.6).

#### `docs/adr/`
Decision records: one living record per topic, edited in place, slug filename, no status field; `docs/adr/README.md` is the registry and carries the Deleted records list (AFDS §5.7).

#### `docs/guidelines/`
Stable repo and team norms too detailed for `AGENTS.md`; no lifecycle status line, because a guideline on the default branch is in force (AFDS §5.10).

#### `docs/roadmap/`
Forward-looking direction and sequencing only (AFDS §5.8).

#### `docs/tech-debt/`
Structural debt worth tracking beyond a single task; resolved items are deleted, not archived (AFDS §5.9).

#### `docs/harness/`
The external harness boundary and the declared harness working directories, each gitignored (AFDS §3).

#### `docs/knowledge/`
Kiki-authored knowledge about external systems the repo does not own; copied upstream or vendor material sits under `docs/knowledge/references/` (AFDS §5.11A).

#### `docs/tools/` and `docs/ci/`
Operator guides for shipped command-line tools, and the CI pipeline's architecture and operating notes (AFDS §5.12).

Legacy buckets such as `docs/design/`, `docs/archive/`, `docs/references/`, or `.context/` retire: add nothing new to them, and reclassify or delete what they hold (AFDS §4).

---

### Phase 5 — Add local/module docs where justified

Identify major modules and add breadcrumb docs where needed (AFDS §5.13, templates in [module-doc-template.md](module-doc-template.md)).

Good candidates are modules with:

- distinct runtime responsibilities
- platform-specific setup or behavior
- non-obvious boundaries
- separate local verification workflows

For each major module, add or tighten:

- `README.md`
- `architecture.md`
- `tests/README.md` if needed

Do not force these onto tiny helper modules.

---

### Phase 6 — Keep tricky material in owning docs

Do not create a new generic deep-dive, appendix, or context bucket.

Route tricky material by ownership:

- module-owned algorithms, invariants, and implementation constraints → module docs
- cross-module tricky behavior and boundaries → `docs/arch/`
- external-system quirks we do not own → `docs/knowledge/`
- harness or environment assumptions → `docs/harness/`

If a narrow investigation does not justify a durable owned doc, extract the important result into the right destination and delete the standalone note.

---

### Phase 7 — Wire in validation and ownership enforcement

Work through the six verification families in AFDS §7.4: `links-and-paths`, `index-completeness`, `harness-boundary`, `decision-records`, `entry-point`, and `structure`. For each family, reuse the checks the repository already runs, then record in the standard's family list which automated check or manual procedure covers the family and what it does not yet cover, keep a checklist item of the family's name for the rest, and declare the reviewing role in `CONTRIBUTING.md`. A family without a script is reviewed by its named checklist item; manual verification remains appropriate where automation costs more than it saves; a new check runs warn-first and becomes blocking only through an explicit, evidence-backed change.

When a rule changes, update its automated check or owning reviewer checklist in the same PR. State requirements and recommendations plainly (AFDS §7.7). Track deferred automation with an owner and a concrete completion condition, keeping manual review in place.

Later, if practical, add:

- contract and doc cross-reference validation
- architecture boundary checks
- required-doc checks for major modules
- checks that major-module entry docs are referenced from the right navigation surfaces

---

### Phase 8 — Clean stale and shadow docs

Once the new structure exists, do a pass to remove shadow documentation.

Look for:

- duplicated architecture explanations
- stale root files
- old planning docs that should be merged upward or deleted
- prose docs restating contracts
- abandoned troubleshooting notes
- historical files still discoverable but no longer correct
- guideline documents with lifecycle status lines: remove the line or delete the document (AFDS §5.10)
- decision records that no longer apply: delete and list under Deleted records (AFDS §5.7)

This phase is important: moving docs without removing shadow copies often preserves the confusion.

---

## 5) Recommended migration order

A practical order for most repos is:

1. Define target structure
2. Inventory docs
3. Trim `AGENTS.md`
4. Create or tighten `MAP.md`
5. Create missing canonical buckets and their indices
6. Move architecture and contract truth first, and register contracts under tiers
7. Move guidelines and decision records
8. Add module docs for major modules
9. Capture tricky ownership in module docs, `docs/arch/`, `docs/knowledge/`, or `docs/harness/`
10. Declare verification coverage and add checks
11. Remove or delete shadow docs

This order tends to reduce confusion early while deferring polish.

Triage during this order applies to lower-risk supporting docs and polish work, not to canonical repo entrypoints or source-of-truth responsibilities.

---

## 6) What not to do during initial gardening

Avoid these traps:

- rewriting everything before deciding ownership
- leaving duplicate truth "temporarily" for too long
- creating many new folders without clear responsibility
- forcing module docs onto every package
- creating a new appendix or deep-dive side bucket instead of documenting the owning subsystem
- mixing roadmap, architecture, and task history into one file
- keeping large root documents because "they still contain useful info"
- delaying validation until after migration is "fully done"
- carrying deferred work in a side list, a status label, or a document outside the repository instead of the standard's migration-state list (AFDS §10)

---

## 7) When to split the work into multiple PRs

Split the initial gardening into multiple PRs when:

- path changes would make review too noisy
- multiple subsystems have different owners
- a large doc move would obscure unrelated code changes
- validation or CI changes need isolated review
- deleting historical docs could be controversial
- a rule in `AGENTS.md`, `CONTRIBUTING.md`, or `docs/guidelines/` changes, which is a PR subject of its own (AFDS §7.2)
- decision records are renamed, which is a rename-only PR separate from any section rewrite (AFDS §8.1)

A reasonable split is:

- PR 1: root cleanup (`AGENTS.md`, `MAP.md`, target tree)
- PR 2: architecture and contracts move, tier registry
- PR 3: guidelines, decision records, tech debt, and harness buckets
- PR 4+: module docs and tricky-ownership cleanup
- final PR: validation coverage and cleanup of shadow docs

---

## 8) Suggested audit questions

Use the Gardening Review Checklist in [documentation-checklists.md](documentation-checklists.md) during migration reviews.

---

## 9) Exit criteria and governance check for the initial gardening pass

The initial gardening pass is complete when:

- `AGENTS.md` is short and navigational, with task-based guidance and within its entry-point budget
- `MAP.md` is accurate, links every bucket index, and lists its accepted deviations
- every bucket index lists exactly the bucket's files
- architecture, contracts, and integration docs have clear homes, and contracts are registered under tiers
- major modules have local docs where justified
- tricky material lives in owning docs rather than in side buckets
- stale shadow docs have been deleted after useful content was merged upward
- every remaining gap is either fixed or listed in AFDS §10
- the AFDS §7.4 family list names an automated check or manual procedure for every family, the checklist has an item of each family's name, and `CONTRIBUTING.md` names who reviews
- ongoing doc maintenance can realistically happen within normal PR flow (AFDS §10.1)

Perfection is not required.

The real success condition is that the repo can now be maintained through **ongoing gardening** instead of recurring large cleanup projects.

---

## 10) Relationship to AFDS

This guide is subordinate to the current version of AFDS.

- **AFDS** defines the enduring documentation standard and the steady-state gardening policy (§10.1).
- **This guide** explains how to migrate an existing repo toward that standard.

If the two ever seem to conflict, the standard is the target state and this guide is migration advice. A PR that changes AFDS sections or policy checks the affected guidance and section citations here in the same PR.

Triage and deferral in this guide are migration tactics only. They are not exceptions to AFDS and are not a way to postpone canonical ownership, source-of-truth cleanup, or core navigation fixes indefinitely.
