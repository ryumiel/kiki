# AFDS Initial Gardening Guide

**Status:** Companion guide to AFDS v2  
**Audience:** Maintainers adopting AFDS v2 in an existing repository with already-accumulated documentation  
**Purpose:** Provide a practical migration playbook for bringing a repo into AFDS shape without confusing migration work with the steady-state documentation standard.

---

## 1) What this guide is for

AFDS v2 defines the **target documentation standard** and the **steady-state gardening rules**.

This guide covers something different:

- how to migrate an existing repo toward AFDS v2
- how to inventory and classify current docs
- how to reduce duplication and drift
- how to reorganize without destabilizing the repo
- how to decide what to keep, split, move, archive, or delete

This is a **migration guide**, not an enduring policy document.

**Important boundary:** triage in this guide is allowed only for sequencing migration work. It does not weaken AFDS v2 requirements or redefine the target steady-state standard.

---

## 2) Core migration principles

1. **Do not rewrite everything at once unless truly necessary.**
   Prefer staged cleanup with clear ownership.
2. **Move before rewriting when possible.**
   A document in the right place but imperfect is often better than a perfect rewrite delayed for weeks.
3. **Reduce duplicate truth early.**
   The biggest source of doc rot is multiple competing explanations.
4. **Shrink the root first.**
   `AGENTS.md` and root-level sprawl create the most confusion.
5. **Make ownership explicit.**
   Each important document should have a clear reason to exist.
6. **Prioritize high-traffic, high-authority docs first.**
   Fix the documents most likely to shape navigation, architecture understanding, and agent behavior before spending time on low-impact cleanup.
7. **Archive or delete aggressively when appropriate.**
   Old, ownerless, duplicated docs are liabilities.
8. **Add validation early.**
   Even basic link/path checks help stop regression during migration.
9. **Use triage only for order of work, not for lowering the standard.**
   Canonical entry docs, source-of-truth docs, duplicate-truth conflicts, and major navigation failures should not be indefinitely deferred.

---

## 3) Expected outcomes

By the end of an initial gardening pass, the repo should have:

- a short navigational `AGENTS.md`
- a reliable `MAP.md`
- a clear destination for architecture, specs, contracts, ADRs, guidelines, and tech debt
- a clear separation between system-wide docs and local/module docs
- a narrow, controlled use of `/.context/`
- reduced duplication
- explicit handling of stale or legacy docs
- at least minimal automated doc validation

It is acceptable if some documents are still rough, as long as:

- they are in the right ownership bucket
- their role is clear
- duplicate truth has been reduced
- future cleanup can happen incrementally

---

## 4) Migration phases

### Phase 0 — Define target structure

Before touching individual files, define the target structure for the repo.

At minimum, decide:

- what stays at root
- whether `docs/specs/`, `docs/adr/`, `docs/guidelines/`, `docs/roadmap/`, `docs/tech-debt/`, and `docs/harness/` will exist
- which modules count as “major modules” and therefore need local docs
- whether `/.context/` will be used initially or introduced later
- what validation can be added immediately

**Deliverable:** a simple target tree and ownership map.

---

### Phase 1 — Inventory current documentation and authority level

Create an inventory of current material, including:

- root markdown files
- `docs/` contents
- module-level docs
- generated docs
- ADR-like historical notes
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
- Keep / Split / Move / Merge / Archive / Delete / Defer
- Destination
- Notes

---

### Phase 2 — Classify each document, including deferral for later gardening

Classify each existing document into one of these actions:

- **Keep** — already in the right place and role
- **Move** — useful, but belongs elsewhere
- **Split** — mixes multiple roles and should be separated
- **Merge** — should be folded into an existing canonical doc
- **Archive** — useful historically, but not active truth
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
- schema descriptions in prose docs → `contracts/` plus links
- stable coding rules in random notes → `docs/guidelines/`

#### Split

Split if the document mixes:

- navigation + implementation detail
- architecture + roadmap + troubleshooting
- interface definitions + behavioral examples
- durable decisions + task history

#### Merge

Merge if multiple docs try to explain the same thing.

Choose one destination as canonical and fold the others into it.

#### Archive

Archive if the material still has historical value but should not remain active truth.

#### Delete

Delete if the document:

- is clearly obsolete
- duplicates a better source
- has no owner or consumer
- contains only transient task context

#### Defer

Defer if the document:

- is not high-priority for the initial pass
- is not actively causing confusion or duplicate-truth risk
- may still need cleanup later, but does not justify migration effort now
- can be clearly tracked for follow-up gardening without pretending it is resolved

Do **not** defer:

- `AGENTS.md` or `MAP.md` when they fail their canonical role
- source-of-truth ownership for important interfaces
- obvious duplicate-truth conflicts
- major navigation breakage
- documentation gaps that materially confuse module or system boundaries

---

### Phase 2.5 — Rename documentation intentionally

Renaming is often part of initial gardening, and filename normalization to match AFDS conventions is usually worth doing when handled cleanly.

Treat renaming as part of improving **clarity, consistency, and stability**, not only as a content rewrite concern.

Rename a document when:

- the current filename does not reflect the document’s real role or topic
- the filename uses ambiguous labels like `final`, `misc`, `notes-v2`, or `temp`
- the file is being moved into a canonical bucket and should match AFDS naming conventions
- multiple similar files need clearer distinction
- a canonical document name is required, such as `AGENTS.md`, `MAP.md`, `README.md`, or `architecture.md`

Do **not** rename a document when:

- the current name is already clear and stable **and** the rename does not improve AFDS consistency, discoverability, or canonicality
- the rename would create unnecessary review churn without improving discoverability or naming consistency
- the document is likely to be deleted, merged, or archived soon anyway

#### Renaming rules during migration

1. Prefer **rename + move** in the same change when both are needed.
2. Prefer stable semantic names over status/history names.
3. Prefer bringing active docs into AFDS naming conventions during the initial gardening pass, even when the change is mostly filename cleanup.
4. Avoid version markers like `v2`, `final`, or `new` in active canonical docs.
5. Avoid dates in filenames unless time is part of the document’s identity.
6. Follow AFDS naming conventions for the destination directory.
7. Update inbound references in the same PR whenever possible.
8. Update `MAP.md` and `AGENTS.md` if the renamed document is linked there.
9. When practical, keep pure rename-only changes separate from content rewrites so `git mv` history stays easy to review.
10. If the rename is large or risky, isolate it from unrelated content rewrites.

#### Recommended rename patterns

- `design-notes-final.md` → `architecture.md`
- `ipc-new.md` → `docs/ipc/voice-pipeline.md`
- `roadmap-v2.md` → `docs/roadmap/01-foundation.md` or `docs/roadmap/overview.md`
- `module_notes.md` → `<module>/README.md` or `<module>/architecture.md`
- `decision-log.md` → `docs/adr/adr-0001-<title>.md` and follow-on ADR files

#### Safety check after renaming

After renaming documentation files, verify:

- links still resolve
- `MAP.md` still points to the best destination
- root navigation still works
- generated indices or validation scripts still pass
- no stale shadow copy remains under the old name
- well-known old filenames are still easy to rediscover during the transition

If a renamed document was previously well known, consider adding a temporary note in `MAP.md` or another obvious navigation point so people can find the new location quickly.

**Rule:** Rename documentation whenever the new name materially improves discoverability, ownership clarity, or consistency with AFDS conventions. During the initial gardening pass, convention-alignment renames are encouraged when they can be done cleanly.

---

### Phase 3 — Fix the root

Start with the root because it shapes first impressions and agent behavior.

#### 3.1 `AGENTS.md`

Reduce `AGENTS.md` into a navigator.

It should contain only:

- repo overview
- golden path
- minimum run/test/debug commands
- top-level repo map
- links to canonical deeper docs

Move detailed material out.

#### 3.2 `MAP.md`

Create or tighten `MAP.md` so it answers “where do I find X?” with minimal ambiguity.

Treat this as the canonical file-discovery index.

#### 3.3 Remove root clutter

Move or delete root files that do not belong there.

Root should stay reserved for:

- entrypoint/navigation
- essential repo metadata
- a very small number of top-level operational docs

---

### Phase 4 — Establish canonical buckets

Move durable material into the right ownership buckets.

#### `docs/arch/`
Use for system shape, runtime topology, module responsibilities, dependency direction, and invariants.

#### `docs/specs/`
Use for product/domain behavior, acceptance criteria, and user-facing semantics.

#### `docs/ipc/`
Use for integration narratives, examples, sequences, and links to contracts.

#### `contracts/`
Use for authoritative machine-readable interface definitions.

#### `docs/adr/`
Use for durable decisions and tradeoffs.

#### `docs/guidelines/`
Use for stable repo/team norms that are too detailed for `AGENTS.md`.

#### `docs/tech-debt/`
Use for structural debt worth tracking beyond a single task.

#### `docs/harness/`
Use when execution is externally orchestrated and the repo needs a clear harness boundary.

---

### Phase 5 — Add local/module docs where justified

Identify major modules and add breadcrumb docs where needed.

Good candidates are modules with:

- distinct runtime responsibilities
- platform-specific setup or behavior
- non-obvious boundaries
- separate local verification workflows

For each major module, add or tighten:

- `README.md`
- `architecture.md`
- `tests/README.md` if needed

Do **not** force these onto tiny helper modules.

---

### Phase 6 — Introduce `.context` carefully

Do not create `/.context/` as a general notes bucket.

Only add a `.context` file when a narrow tricky topic clearly needs extra explanation beyond code + normal docs.

A good test is:

> Would a competent engineer or agent still misunderstand this narrow topic even after reading the module docs and system docs?

If yes, a `.context` file may be justified.

If no, do not create one.

---

### Phase 7 — Wire in validation and ownership enforcement

Add as much mechanical validation as is practical early in the process.

At minimum, consider:

- broken link checks
- markdown linting
- validation that referenced paths exist
- checks that canonical docs are present
- checks that generated indices are refreshed when applicable

Later, if practical, add:

- contract/doc cross-reference validation
- architecture boundary checks
- required-doc checks for major modules
- checks that major-module entry docs are referenced from the right navigation surfaces when appropriate
- checks that remaining deferred docs are still tracked intentionally, if you maintain a defer list

---

### Phase 8 — Clean stale and shadow docs

Once the new structure exists, do a pass to remove shadow documentation.

Look for:

- duplicated architecture explanations
- stale root files
- old planning docs that should be archived
- prose docs restating contracts
- abandoned troubleshooting notes
- historical files still discoverable but no longer correct

This phase is important: moving docs without removing shadow copies often preserves the confusion.

---

## 5) Recommended migration order

A practical order for most repos is:

1. Define target structure
2. Inventory docs
3. Trim `AGENTS.md`
4. Create/tighten `MAP.md`
5. Create missing canonical buckets
6. Move architecture and contract truth first
7. Move guidelines and decisions
8. Add module docs for major modules
9. Add `.context` only where justified
10. Add validation
11. Remove/archive shadow docs

This order tends to reduce confusion early while deferring polish.

Triage during this order should be applied to lower-risk supporting docs and polish work, not to canonical repo entrypoints or source-of-truth responsibilities.

---

## 6) What not to do during initial gardening

Avoid these traps:

- rewriting everything before deciding ownership
- leaving duplicate truth “temporarily” for too long
- creating many new folders without clear responsibility
- forcing module docs onto every package
- turning `/.context/` into a note graveyard
- mixing roadmap, architecture, and task history into one file
- keeping large root documents because “they still contain useful info”
- delaying validation until after migration is “fully done”

---

## 7) When to split the work into multiple PRs

Split the initial gardening into multiple PRs when:

- path changes would make review too noisy
- multiple subsystems have different owners
- a large doc move would obscure unrelated code changes
- validation or CI changes need isolated review
- archiving/deleting historical docs could be controversial

A reasonable split is:

- PR 1: root cleanup (`AGENTS.md`, `MAP.md`, target tree)
- PR 2: architecture/contracts move
- PR 3: guidelines/ADRs/tech debt/harness buckets
- PR 4+: module docs and selective `.context`
- final PR: validation and cleanup of shadow docs

---

## 8) Suggested audit questions

Use these during migration reviews:

- Are any deferred items actually canonical or source-of-truth problems that must be fixed now?

- Are we fixing the highest-traffic, highest-authority docs first?
- Can a newcomer find the main architectural overview quickly?
- Can an agent answer “where is X?” from `MAP.md` reliably?
- Is every important interface owned by `contracts/`?
- Does `AGENTS.md` stay navigational rather than encyclopedic?
- Are there any duplicate sources of truth left?
- Are module docs only present where they are justified?
- Is `.context` being used narrowly?
- Is the external harness boundary clearly documented?
- Can doc validation catch obvious regression?

---

## 9) Exit criteria and governance check for the initial gardening pass

The initial gardening pass is complete when:

- `AGENTS.md` is short and navigational
- `MAP.md` is accurate and useful
- architecture, contracts, and integration docs have clear homes
- major modules have local docs where justified
- `.context` is controlled and intentional
- stale shadow docs have been archived or removed
- every remaining active doc has a clear owner/bucket or is explicitly deferred for later gardening
- at least minimal validation is running
- ongoing doc maintenance can realistically happen within normal PR flow

Perfection is not required.

The real success condition is that the repo can now be maintained through **ongoing gardening** instead of recurring large cleanup projects.

---

## 10) Relationship to AFDS v2

This guide is subordinate to AFDS v2.

- **AFDS v2** defines the enduring documentation standard.
- **This guide** explains how to migrate an existing repo toward that standard.

If the two ever seem to conflict, AFDS v2 should be treated as the target state and this guide as migration advice.

In particular, triage and deferral in this guide are migration tactics only. They are not exceptions to AFDS v2 and must not be used to indefinitely postpone canonical ownership, source-of-truth cleanup, or core navigation fixes.

