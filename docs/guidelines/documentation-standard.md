# Agent-Friendly Documentation Standard (AFDS)

**Applies to:** Any code repository where AI agents and humans must reliably discover architecture, contracts, operating constraints, and verification paths. This copy is Kiki's: where a rule needs a repository-specific value, the value given is Kiki's.\
**Goal:** Make repository knowledge discoverable, durable, low-rot, and legible to both humans and agents.

---

## 1) Purpose

This standard keeps repository documentation discoverable, consistent with code, and clear about ownership. Canonical documents hold current rules and decisions; navigation points readers to those owners without duplicating their contents.

Documentation checks and focused review prevent stale commands, broken links, conflicting rules, and unclear verification claims. Agents start with a concise entry point and load further guidance when their task needs it.

AFDS governs repository documentation rather than task planning. Migration work is tracked separately from current policy (§10); Git history and pull requests record how the policy changed.

---

## 2) Core principles (non-negotiable)

1. **One canonical agent entry point:** `AGENTS.md` at repo root.
   - It is a short table of contents, not an encyclopedia.
2. **One canonical answer to "where is X?":** `MAP.md` at repo root.
   - `MAP.md` links to each bucket's index; it does not duplicate any bucket's full listing. Each bucket has one complete index (§5.2).
3. **One source of truth per concern:**
   - Agent entry point → `AGENTS.md`
   - Navigation / file discovery → `MAP.md`
   - Interfaces / schemas → `contracts/`; which artifact is authoritative for each interface → `contracts/README.md` (§5.6)
   - System architecture → `docs/arch/`
   - Product / domain behavior → `docs/specs/`
   - Decisions / rationale → `docs/adr/`
   - Tech debt register → `docs/tech-debt/`
   - Contribution flow → `WORKFLOW.md`
   - Repository rules and declarations (commit and PR policy, language, issue tracker, verification reviewer) → `CONTRIBUTING.md`
4. **Contract-first interfaces:** cross-module interfaces are authoritative and machine-readable, and each is registered under the tier that says which artifact wins (§5.6).
5. **Progressive disclosure:** agents should start from a small stable entry point, then load deeper docs only when needed.
6. **Docs close to change:** local/module-specific knowledge should live near the module when possible.
7. **Mechanical anti-rot:** wherever possible, correctness of docs and structure should be enforced by scripts, CI, or lint rules.
8. **Durable repo knowledge only:** the repository stores durable knowledge, not ephemeral run-state owned by an external harness.
9. **Verify requirements:** use automated checks or the owning reviewer checklists to verify mandatory rules (§7.4). State requirements and recommendations plainly (§7.7).
10. **In force only:** every rule and decision on the default branch is in force. Proposals, drafts, and replaced text live in pull requests and git history, not in lifecycle labels on guideline documents or decision records, and not in retained files. A priority field in a tech-debt entry, a roadmap item's status in `docs/roadmap/`, a specification's status marker in `docs/specs/`, and transition state described in an architecture document are not lifecycle labels.
11. **Documentation process is governed here; system decisions are governed in `docs/adr/`.** This standard governs documentation structure and process, including the decision-record process (§5.7). Decision records govern decisions about the system. A decision record that relocates a documentation source of truth amends this standard in the same PR (§5.7), so the exception is stated where a reader looks for the rule.

---

## 3) What AFDS explicitly does **not** do

AFDS does **not** require in-repository task plans.

If execution plans, task state, progress tracking, or orchestration are managed by an external harness, the repo should not duplicate that live state. Instead, the repo should document:

- harness-facing assumptions
- repository boundaries
- required contracts
- expected inputs/outputs
- reproducibility and verification paths
- stable decision records that outlive any single run

In short:

- **Repo owns durable truth**
- **Harness owns active execution state**

The repository declares its harness working directories as an explicit list of gitignore globs in [docs/harness/external-harness-boundary.md](../harness/external-harness-boundary.md) (for example `.ephemeral/`). Declared paths are never tracked.

---

## 4) Required repository layout (baseline)

Your repository **must** have:

- `AGENTS.md` — canonical agent entry point
- `MAP.md` — canonical navigation index
- `docs/arch/` — system architecture and runtime topology
- `docs/ipc/` — protocol and integration narratives. This path is a must wherever two or more components exchange protocol messages across a boundary: independently deployed services, separate processes, or threads and workers inside one process that communicate only by message passing, where the message shape is consumed outside the owning module. Kiki has several such boundaries; [docs/ipc/README.md](../ipc/README.md) indexes them.
- `contracts/` — authoritative machine-readable schemas and contracts, with `contracts/README.md` as the authority-tier registry (§5.6)

Your repository **should** have:

- `docs/specs/` — product/domain/feature specifications
- `docs/adr/` — decision records (§5.7)
- `docs/guidelines/` — engineering, testing, logging, schema, and doc rules
- `docs/roadmap/` — roadmap direction, target outcomes, and sequencing
- `docs/tech-debt/` — known debt and cleanup backlog
- `docs/harness/` — external harness boundary, assumptions, and the declared harness working directories (§3)
- `WORKFLOW.md` — the contribution-flow document: how to pick work, open an issue, implement, open a PR, and follow through after merge
- `CONTRIBUTING.md` — the repository-rules document: commit and PR policy, hook usage, and the repository's declarations (language, issue tracker, verification reviewer)

Your repository **may** have:

- `docs/knowledge/` — Kiki-authored integration knowledge about external systems the repo does not own; copied upstream or vendor material sits under `docs/knowledge/references/` (§5.11A)
- `docs/tools/` — operator guides for the command-line tools this repository ships (§5.12)
- `docs/ci/` — the CI pipeline's architecture and operating notes (§5.12)
- `README.md` — optional root landing page for first-visit context; helpful but not canonical for navigation or repo truth
- per-module breadcrumb docs — for major modules only
- `docs/generated/` — only when a generator exists in the repo and CI checks freshness
- `tests/e2e/` — when the repo keeps end-to-end scenarios at the root rather than beside the component they exercise
- `INDEX.json` or similar — only if generated from the buckets it indexes

**Accepted deviations.** A repository lists, under an "Accepted deviations" heading in `MAP.md`, any "should" path it intentionally does not have. Each entry states why the path is absent and the condition under which it is revisited (a trigger, not a date). A listed deviation is not a gardening finding. An unlisted missing "should" path is a finding, and so is a listed deviation whose revisit condition has been met. A "should" path that a mandatory rule elsewhere in this standard requires (`docs/adr/` for §5.7, `docs/harness/` for §3, `CONTRIBUTING.md` for §7.4 and §8) cannot be listed as a deviation. A repository with no deviations says so under the heading. Review affected deviations when their assumptions or revisit conditions change (§10.1). A repository missing a **must** path is not conformant.

**Legacy note:** AFDS does not define generic `docs/design/`, `docs/archive/`, `docs/references/`, or `/.context/` buckets. If a repo already has them, treat them as retiring migration leftovers: do not add new entries, and reclassify or delete contents until the buckets disappear. Copied reference material belongs under `docs/knowledge/references/`.

---

## 5) Document responsibilities

### 5.1 `AGENTS.md` (root, canonical)

**Purpose:** Let an agent or new engineer orient within minutes.

**Must include:**

- one-paragraph repo overview
- golden path / end-to-end flow
- minimum run / test / debug commands
- task-based links to relevant guidance and `MAP.md`, the canonical repository map (§7.6)

**Must not include:**

- exhaustive subsystem detail
- long troubleshooting sections
- deep implementation notes
- duplicated contract descriptions
- historical planning logs
- a directory or bucket inventory, or a question-to-file index, that duplicates `MAP.md`

**Rules:**

- `AGENTS.md` is a navigator, not a knowledge dump; the lists above are the rule.
- Its run, test, and debug command lists are the repository's representative command table. A PR that adds, removes, or renames a root-level command those lists carry updates them in the same PR (§7.2). This is the one hand-kept enumerable list that §7.1 exempts from the subset sentence, because this same-PR rule keeps it current.
- It stays within the entry-point size limit and guides readers to documents when their task needs them (§7.6).

**Soft constraint:** `AGENTS.md` should be scannable in under 2 minutes.

**Concrete structural limits (recommended):**

- aim for roughly 400–900 words; the upper limit is defined in §7.6
- 5–8 top-level sections
- keep sections short; if a section starts carrying subsystem detail, move that detail to a lower-level doc
- prefer links outward over embedded detail

---

### 5.1A `README.md` (root, optional landing page)

**Purpose:** Give first-visit readers a short answer to what the project is, why it exists, and what to open next.

**If present, it may include:**

- a concise product or repository overview
- current scope or status at a high level
- a short statement of user value or problem framing
- links outward to canonical docs

**Must not include:**

- canonical navigation rules that compete with `MAP.md`
- contributor workflow details that belong in `WORKFLOW.md` or `CONTRIBUTING.md`
- detailed architecture that belongs in `docs/arch/`
- authoritative behavior, contract, or policy definitions that belong elsewhere

**Rule:** Root `README.md` is optional. If it exists, it is a landing page, not a canonical navigation or source-of-truth document; the lists above are the rule.

---

### 5.2 `MAP.md` (root, canonical index)

**Purpose:** Answer "Where do I find X?" reliably.

**Format requirement:** Map common questions to the single best file, folder, or test entry point.

**Rules:**

- If files move, `MAP.md` and the owning bucket index are updated in the same PR. Stale Markdown links fail `npm run validate:docs`; missing entries are reviewed.
- `MAP.md` is the canonical index. Any other question-to-file index in the repository is a duplicate source of truth (§7.1).
- `MAP.md` links to each bucket's index and names at most ten entries per bucket that a reader most often needs. It never carries a bucket's full listing.
- A **bucket** is a top-level directory under `docs/` that §4 or §5 names. A bucket index (`docs/adr/README.md`, `docs/specs/README.md`, `docs/guidelines/README.md`, and similar) is a committed, hand-maintained file that lists exactly the bucket's files other than itself. Verification compares the listing with the directory; nothing generates the index in CI, because a commit must be complete on its own.
- A local script may write the committed file: the committed file is the artifact, and the check reads it rather than regenerating it. "No generated artifacts" in this standard means no reliance on uncommitted or CI-produced output as a source of truth; a check that regenerates committed files and fails on a diff (`npm run validate:tsrs`, `generate:contracts -- --check`) is the accepted pattern.
- A second listing of the same bucket anywhere in the repository is not allowed. `contracts/README.md` is a tier registry that names members by pattern, not a bucket index; §5.6 governs it.
- `MAP.md` carries the "Accepted deviations" list (§4).
- `MAP.md` is a root-only filename (§8.1).

---

### 5.3 `docs/arch/` (system architecture)

**Purpose:** Explain the current system-level, cross-module, and cross-cutting architecture.

**Should cover:**

- major subsystems and responsibilities
- runtime topology
- dependency direction rules
- data/control flow between modules
- boundaries and invariants
- reliability, observability, and failure domains
- cross-module architecture deep dives when they document the current chosen architecture

**Rule:** System-wide structure belongs here, not in `AGENTS.md`.

**Clarification:** Architecture docs may describe the current state, intended direction, active transitions, and in-progress seams. They do not need to pretend the system is fixed. Transition state belongs inside the document and is not a lifecycle label (§2 principle 10); folder choice follows scope.

---

### 5.4 `docs/specs/` (product/domain specs)

**Purpose:** Capture durable product and domain behavior.

**Examples:**

- feature behavior
- domain rules
- acceptance criteria
- UX flows
- grading rubrics
- terminology

**Rule:** Specs describe intended behavior, not implementation detail.

**Clarification:** If a document defines intended behavior, goals, constraints, or success criteria, it belongs in `docs/specs/`. If it describes current system shape or module boundaries, it belongs in `docs/arch/`. If it records a decision with cross-module or long-lived consequence and its rationale, it belongs in `docs/adr/`; a module-local decision belongs in that module's docs.

---

### 5.5 `docs/ipc/` (protocols & integration)

**Purpose:** Make cross-module communication unambiguous.

**Must include:**

- human-readable overview
- links to authoritative contracts
- real payload examples
- request/response or event sequences
- invariants and compatibility notes

**Must not do:**

- restate every contract field in prose

**Rule:** Explain intent, sequencing, invariants, and examples; the must-not list above is the rule. Contracts own field definitions.

---

### 5.6 `contracts/` (authoritative schemas and the authority-tier registry)

**Purpose:** Single source of truth for interfaces, and the single place that says which artifact is authoritative for each interface shape.

**Authority tiers.** Every interface this repository documents belongs to one tier, and `contracts/README.md` (the tier registry) lists every registered contract under its tier:

- **Code-originated cross-boundary types.** The Rust type is authoritative; generated TypeScript and any companion Markdown follow it.
- **Consumer-facing data contracts.** The JSON Schema or JSON data file is authoritative; generated Rust and TypeScript enums and types follow it; companion Markdown explains.
- **Generated verification artifacts.** Fixtures and examples verify compatibility; they never supersede the artifact they were generated from.
- **Test fixtures that are not contracts.** Curated subsets used by tests; they mirror nothing and define no surface.
- **External data-contract mirrors.** An upstream project owns the shape; local descriptions are mirrors updated when upstream changes.
- **Repository-internal boundaries.** Crate-to-crate APIs and in-process traits are owned by code and tests and have no contract artifact.

The rationale for the split between code-originated and data-originated sources of truth is the decision record [contract-source-of-truth.md](../adr/contract-source-of-truth.md); the remaining tiers are documentation classifications defined here, and the registry holds the current assignment of artifacts to tiers.

**Rules:**

- Contracts are machine-readable. Cross-module interfaces belong here.
- Every registered contract names its tier in `contracts/README.md`; a new contract artifact is registered in the PR that adds it.
- Machine-readable beats companion Markdown for the shape it covers. A local mirror that disagrees with its upstream is the defect. Two local artifacts that claim the same shape are reconciled in the same PR.
- Contract changes update related docs, examples, generated code, and tests in the same PR.
- Prose documents link to contracts instead of duplicating them (§7.1).

---

### 5.7 `docs/adr/` (decision records)

**Purpose:** Preserve the current decision, its durable "why", and the alternatives it rejected, for choices with cross-module or long-lived consequence. The bucket keeps its name; "ADR" still means a record of an architecture decision.

**Model:** one living record per decision topic. The body is always the current decision. When the decision changes, the record changes in place, the change is logged in one line inside the record, and the option it abandoned is appended to the rejected list. Git history holds the diff; the record holds the narrative.

**Should this record exist?** Two tests, both: someone outside the owning module has to live with the choice; and a newcomer would plausibly re-propose a rejected option. Two "no" answers mean no record.

**Use for:**

- architecture and boundary decisions
- technology adoption or removal
- schema evolution policy
- tradeoffs whose rejected alternatives a future reader must know

**Do not use for:**

- implementation choices owned by one module (crate or type names, file layout, internal APIs); these belong in module docs
- anything a spec or contract owns; the record links to it and never restates it
- task notes, brainstorming without an outcome, execution status

**Required sections,** in this order: an H1 naming the topic as a noun phrase, `## Context`, `## Decision`, `## Rationale`, `## Rejected alternatives`, `## Consequences`, `## Decision history`. No other H2 is required; `## Related` is permitted as the last section. The template is [decision-record-template.md](decision-record-template.md).

**Rules:**

- **Identity is the slug.** Files are named `docs/adr/<slug>.md` with no numeric prefix (§8.1). A slug is stable; a rename follows §8.1.
- **One topic per record.** Two records share a topic if either `## Decision` cannot be applied without reading the other; decisions that can change independently are separate records.
- **Absorption.** When one record absorbs another, the absorbing record appends the absorbed record's history lines verbatim plus one provenance line `absorbed <slug>`, and the absorbed record is deleted and listed in the same PR (below). Copied and provenance lines do not count against the one change-summary line the edit rule below requires.
- **No status field.** A record on the default branch is in force (§2 principle 10). A record may merge ahead of the code that implements it; `## Consequences` states what is not yet true and the implementing PR removes that clause. There is no `Proposed` (proposals are PRs), no `Superseded` (a replaced decision is an edit to its topic record), and no `Retired` (an obsolete record is deleted).
- **Replacing a decision.** If the new decision answers the same question the record already answers, edit the record in place: the decision it held moves to `## Rejected alternatives` with the date and the reason it was abandoned, the body states the new decision, and one history line is appended. If the question itself has changed, or another record absorbs the topic, delete the record and list it (next rule). The topic test above decides between the two.
- **Obsolete records are deleted and listed.** When a decision stops applying or its record is replaced, the PR that makes it obsolete deletes the record and discloses the deletion first in its summary (§7.2). The same PR adds one line to the "Deleted records" list in `docs/adr/README.md`: slug, title, date, PR, why, and the successor slug or "none". If another record absorbs the decision, that record also appends a history line containing the deleted slug verbatim. Git history keeps the deleted text; the README explains how to reach it. Gardening deletes and lists any obsolete record that was missed (§10.1).
- **Partial replacement splits the record.** When only part of a decision is replaced, the surviving part moves to its own topic record in the same PR, and each record's history line names the other slug.
- **Edit in place; log structural edits.** A PR that edits `## Decision`, `## Rationale`, or `## Rejected alternatives` appends exactly one new change-summary line to `## Decision history`: date, what changed, why, and a verified PR or commit link. Provenance lines (`absorbed <slug>`, `renamed from <slug>`) and history copied from an absorbed record are additional and exempt from the count. Edits confined to `## Context`, `## Consequences`, links, or formatting need no line. The body already reflects the change; the line is a log entry, not a patch. The intent is that any change to what a reader concludes leaves a line; the section rule is the checkable proxy.
- **Rejected alternatives are append-only.** Each entry names the option, why it was rejected or abandoned, and the date. Entries are never edited or removed, with one exception: when a linked record is renamed or deleted, the link destination is repointed (§8.1 rename procedure) while the option, reason, and date stay as written. When a rejected option is adopted again, its entry stays, the option it displaces gets a new entry, and the history line records the reversal. This is what lets a reader reconstruct a reversal from one file.
- **No amendment blocks.** The body is never a base plus patches a reader must apply mentally.
- **Link, never restate.** Shape and behavior live in `contracts/` and `docs/specs/`; the record cites them. *(Advisory; litmus test in the template)*
- **Citation form.** Inside Markdown, link the file. Outside Markdown (source comments, configuration, scripts), cite the record by its repository path `docs/adr/<slug>.md`. Because the record is edited in place, a citation stays correct when the decision changes.
- **A record that relocates a documentation source of truth amends this standard in the same PR** (§2 principle 11). The record holds the system rationale; this standard holds the documentation rule.
- **Registry.** `docs/adr/README.md` is hand-maintained and complete. It holds the listing of every record with its title or a one-line summary, alphabetically by slug; a "Deleted records" list (slug, title, date, PR, why, successor or "none"); and a short "Finding deleted or renamed records" guide giving the git commands that list deletions under the folder, follow a file through renames, and print a deleted file's last content from its parent commit. Recency needs no list; `git log -- docs/adr/` answers it. Nothing generates the file.

---

### 5.8 `docs/roadmap/` (direction, not live plans)

**Purpose:** Describe roadmap direction, roadmap items, and sequencing.

**May include:**

- phases
- roadmap items or other target outcomes
- dependencies between roadmap items
- exit criteria for major stages

**Must not become:**

- a live task tracker
- a duplicate of external harness plans
- a storage area for completed phase history or retired planning docs

**Rule:** `docs/roadmap/` stays forward-looking. Once a roadmap item stops guiding active work, fold any durable conclusion into owned docs and delete the stale standalone plan.

---

### 5.9 `docs/tech-debt/` (debt register)

**Purpose:** Track active structural debt that should survive beyond any one run or PR.

**Clarification:** Tech debt is a class of future problem or issue, not a roadmap item by default. If resolving a debt item becomes a project-level target outcome, the roadmap may reference it, but the debt record still belongs in `docs/tech-debt/` while the debt remains active.

**Recommended fields:**

- title
- affected module(s)
- impact
- why it exists
- cleanup trigger or suggested fix
- priority

**Rule:** Keep debt explicit and discoverable while it is active. When debt is resolved, delete the debt record rather than keeping a resolved-debt archive in `docs/tech-debt/`. If the resolution produced durable decisions, behavior changes, constraints, or maintenance guidance that are not obvious from code alone, update the owning docs in the same change.

---

### 5.10 `docs/guidelines/` (rules and norms)

**Purpose:** Hold reusable engineering guidance that is too detailed for `AGENTS.md`.

**Examples:**

- coding conventions
- schema naming rules
- logging/observability rules
- testing guidance
- documentation update rules
- review expectations

**Rules:**

- Move stable guidance here when `AGENTS.md` starts getting crowded.
- Guideline documents carry no lifecycle status line. A guideline is in force once merged; drafts live in pull requests. A placeholder status line inside a template for another bucket's documents (the roadmap item template, for example) is part of the template, not a lifecycle line of the guideline.
- The bucket index is [docs/guidelines/README.md](README.md) (§5.2).

---

### 5.11 `docs/harness/` (external harness boundary)

**Purpose:** Document how the repository relates to an external harness.

**Should include:**

- what the harness is expected to provide
- what the repository exposes or assumes
- boundary contracts and handoff artifacts
- reproducibility requirements
- limitations and non-goals
- the declared list of harness working directories (§3)

**Must not include:**

- live task state
- active progress notes
- ephemeral plan history

---

### 5.11A `docs/knowledge/` (external integration knowledge)

**Purpose:** Hold Kiki-authored knowledge about external systems the repo does not own when that knowledge is useful but is not the canonical architecture, spec, decision, or contract truth.

**Use for:**

- stable operating notes about external systems or tools
- field-proven integration quirks, pitfalls, and debugging guidance
- Kiki-authored usage guidance for vendor or proprietary ecosystems when module docs would be overloaded

**Copied reference material.** Copied upstream or vendor material (API references, protocol snapshots) may be kept under `docs/knowledge/references/`. It is never canonical for repository behavior; the subfolder's `README.md` labels it as copied. Kiki-authored knowledge about the same system stays at the bucket's top level.

**Must not become:**

- a shadow architecture tree
- a shadow specs tree
- a dumping ground for uncategorized notes
- a generic appendix bucket for internal design work
- an archive of decision-shaping research once the important result has been merged into owned docs

**Rule:** Use `docs/knowledge/` only for Kiki-authored external integration knowledge and, under `references/`, copied material about those systems. Internal tricky logic belongs in module docs if one module owns it, in `docs/arch/` if it crosses module boundaries, and in `docs/harness/` when it is really a harness or environment assumption. Stale or superseded investigations should be merged upward and the standalone note deleted once its durable result lives in owned docs.

---

### 5.12 `docs/tools/` and `docs/ci/` (Kiki-defined buckets)

Kiki defines two buckets the generic layout does not. Each takes one complete index (`README.md`) like every other bucket (§5.2).

**`docs/tools/` — operator guides for shipped command-line tools.**

- **Purpose:** how a person or agent runs a tool this repository ships: invocation, preconditions, safety checks, and recovery.
- **Use for:** per-tool runbooks; live-test procedures that drive an external system from a shipped tool.
- **Must not include:** the tool's architecture (module docs); contributor flow (`WORKFLOW.md`); knowledge about the external system itself (`docs/knowledge/`).
- **Rules:** a tool doc states trigger, preconditions, steps, verification, and recovery, in that order. When a tool's subcommands, flags, defaults, or safety behavior change, its doc changes in the same PR (§7.2). Enumerable facts (subcommands, flags) are linked to the source or to the tool's help output rather than restated (§7.1).

**`docs/ci/` — CI pipeline architecture and operating notes.**

- **Purpose:** how the CI workflows are structured, why, and what to do when a job misbehaves.
- **Use for:** pipeline topology and job dependencies; caching and bandwidth strategy; failure triage notes.
- **Must not include:** the workflow definitions themselves (`.github/workflows/`, which the docs link to); repository-wide verification policy (§7.4, with the reviewer declared in `CONTRIBUTING.md`).
- **Rules:** when a workflow changes shape (jobs added, removed, reordered, or re-gated), `docs/ci/` changes in the same PR (§7.2).

A bucket for deployment runbooks (`docs/ops/`) is not defined here: Kiki ships desktop and command-line binaries and operates no deployment. If a deployment runbook is ever needed, add the bucket with its own §5 section and update the affected navigation and verification guidance (§7.2).

---

### 5.13 Per-module docs (breadcrumb docs)

**Purpose:** Keep local knowledge close to the module.

Each **major module** should include:

- `<module>/README.md`
  - purpose, public surface, entry points, dependencies, quickstart
- `<module>/architecture.md`
  - local data flow, design decisions, non-obvious constraints, failure modes
- `<module>/tests/README.md` or equivalent
  - how to run local tests, fixtures, env vars, scenario notes

**Rules:**

- Use these for major modules, not every tiny helper package.
- Keep them local and scoped.
- Do not duplicate system-wide architecture that belongs in `docs/arch/`.
- Put tricky algorithms, non-obvious invariants, and implementation constraints here when one module clearly owns them.

**Use when:**

A module has enough complexity that a reader cannot answer the following from code alone:

- What does this module own?
- Where are its entry points?
- What are its boundaries?
- How do I test it?
- What non-obvious constraints matter?

---

## 6) Boundary rules: where information belongs

Use this routing table when deciding where to put documentation:

- "What is this project at a glance?" → `README.md` if present
- "What is this repo and how do I start?" → `AGENTS.md`
- "Where do I find X?" → `MAP.md`
- "How do I pick work, open an issue, or open a PR?" → `WORKFLOW.md`
- "What are the commit and PR rules, and what has this repository declared?" → `CONTRIBUTING.md`
- "What is the system shape?" → `docs/arch/`
- "What behavior should the product have?" → `docs/specs/`
- "What is the contract between systems?" → `contracts/`
- "Which artifact is authoritative for this interface shape?" → `contracts/README.md`
- "How do these systems talk?" → `docs/ipc/`
- "Why did we choose this design, what is the current decision, and what was rejected?" → `docs/adr/<slug>.md`; its `## Decision history` says how it got there
- "What major work remains over time?" → `docs/roadmap/`
- "Where is the current or in-progress cross-module architecture for <area>?" → `docs/arch/`
- "Where does module-owned subsystem architecture belong?" → module docs
- "Where is the supporting investigation, appendix, or field analysis for <area>?" → merge its durable result into the canonical owned doc; use module docs for module-owned internals, `docs/knowledge/` for external systems we do not own, and `docs/harness/` for harness or environment assumptions
- "What structural debt is known?" → `docs/tech-debt/`
- "What are the team/repo rules?" → `docs/guidelines/`
- "How does the external harness relate to this repo, and which directories does it own?" → `docs/harness/`
- "Where does Kiki-authored integration knowledge about an external system belong?" → `docs/knowledge/` or module docs
- "Where is copied upstream or vendor reference material?" → `docs/knowledge/references/`
- "How do I run or recover with a command-line tool this repo ships?" → `docs/tools/`
- "How is CI structured, and what do I do when a job misbehaves?" → `docs/ci/`
- "How does this module work locally?" → module docs
- "Why is this one tricky thing the way it is?" → module docs if one module owns it, `docs/arch/` if it is cross-module, `docs/knowledge/` if it is an external-system quirk, or `docs/harness/` if it is really a harness/environment constraint

---

## 7) Governance to prevent doc rot

### 7.1 No duplicate sources of truth

If something is authoritative, it must live in exactly one place.

At minimum:

- agent entry point → `AGENTS.md`
- navigation index → `MAP.md`
- interfaces → `contracts/`; the authority tier of each interface → `contracts/README.md`
- decisions → `docs/adr/<slug>.md`, one record per topic
- current system architecture overview → `docs/arch/`
- contribution flow → `WORKFLOW.md`
- repository rules and declarations → `CONTRIBUTING.md`

**Code is the fact.** When a document and the code disagree about what the system does, the document is the defect: fix the document, or fix the code and say in the PR that the document was right. A document never wins by being older or more detailed.

**Link enumerable code facts; do not restate them.** Lists of commands, subcommands, event channels, environment variables, config keys, enum variants, struct fields, ports, and crate or package dependencies are enumerable from the code. A document links to the owning source file, to the generated index, or to the command that prints the list; it does not hand-copy the list. A short representative subset is allowed when the sentence says it is a subset and links to the full set.

**Checks are code.** A script, hook, workflow, or lint is code for this section: what it checks is defined by its own source, file list, or path filter. A reference to a check, a registry entry in `contracts/README.md`, or a §10 item names the check or artifact that holds the authority and does not copy its file list, path filter, or accepted inputs; where the sentence needs the scope, it links to the list that defines it. It may state which part of a requirement the check does not verify and how that part is reviewed, because that gap is the document's own fact. When no artifact holds the authority for a fact a document needs (an artifact with no tier, a fixture with no stated generator, a check that is itself wrong), the PR decides or fixes it in the owning place instead of describing around the gap.

### 7.2 Same-PR update rules

A PR must update docs when it changes:

- interfaces or contracts, and the tier registry when an artifact is added or reclassified
- a decision with cross-module or long-lived consequence, made or changed: the topic record is added or edited (§5.7)
- major file paths or directory layout (`MAP.md` and the owning bucket index)
- module boundaries
- externally visible behavior
- run, test, or debug procedures, including root-level commands that `AGENTS.md` lists
- tricky logic requiring new local context
- a shipped tool's subcommands, flags, defaults, or safety behavior, or a CI workflow's shape (`docs/tools/`, `docs/ci/`)
- anything that makes a decision record's `## Decision` or `## Consequences` untrue: if the decision's subject is preserved, edit in place with a history line; if the subject itself is replaced, delete the record, list it under Deleted records, and create the new topic record in the same PR

**Rule changes are their own subject.** A PR that changes a rule in `AGENTS.md`, `CONTRIBUTING.md`, or `docs/guidelines/` states that change as its subject, or leaves it out. Stating it means a title scope naming the docs or guidelines area, with the change listed first in the summary. Rule changes do not ride on feature PRs.

**Record changes are disclosed.** A decision-record edit or deletion follows the same rule unless the PR's own code change makes it necessary under the list above. A causally required record change rides in that PR and is disclosed first in the summary and in the PR template's Documentation Impact section, naming the record and whether it was edited, deleted, or replaced. A record change with no such cause is its own PR.

**A rule change updates its verification.** A PR that adds, loosens, or removes a mandatory rule updates the rule's check or checklist item in the same PR.

### 7.3 Review checklists

Use [documentation-checklists.md](documentation-checklists.md) for the quick review checklist and gardening checklist. AFDS defines the policy; the checklist doc is the fast operational lookup.

### 7.4 Verification coverage

Six verification families name what must be checked. Each family names its verification method below: a script or a tracked reviewer checklist. A new automated check ships warn-only; promotion to a failing check requires an explicit change supported by evidence that its results are reliable and actionable. Until a family's check covers a requirement, the documentation checklist item of the same name covers it.

**Declared coverage.** The family list below is this repository's declaration of how each family is verified: each entry names its script or manual procedure; the checklist item of the same name covers requirements not covered by automation. `CONTRIBUTING.md` declares who reviews; when a check runs is defined by the hook and workflow that run it. A family that does not apply states why and what change would make it apply. No table or registry elsewhere duplicates this list.

Reuse existing checks first, and automate a recurring, concrete failure when the review work and errors it avoids justify implementing, tuning, and maintaining the check. A tracked reviewer checklist is a valid verification method while a check is pending or where automation costs more than it saves; it has no automatic expiry merely because it is manual. A mandatory rule needs a mechanical check or a tracked reviewer checklist. Deferred automation is tracked with an owner and a concrete completion condition; manual review covers the rule in the meantime. Recommendations do not waive requirements of this standard.

**Verification families and methods:**

- `links-and-paths` — every Markdown link resolves relative to its containing file, without a root-relative or `../`-stripping fallback; bounded path-like inline text in tracked text and `docs/adr/*.md` citations resolves unless the containing sentence marks it illustrative, external, or absent. `scripts/validate-doc-paths.mjs` keeps its legacy repository-Markdown unresolved-link scan blocking, and reports strict resolution, fallback-only paths, fragments, reference links, inline paths, and citations as advisory coverage. Outside Markdown, literal `docs/adr/<slug>.md` citations (ASCII letters, digits, hyphens, or underscores, optionally followed by numeric line/column suffixes) resolve from the repository root; bare and backtick forms share one check. This does not parse source-language comments or evaluate constructed paths. Exception markers are read from prose rather than path spelling, code, or link labels; sentences with multiple references remain advisory for manual assessment instead of automatically exempting every candidate. Inline checks accept standalone static path tokens (Unicode letters, marks, and digits plus `.`, `_`, `-`, `/`, `\`, `%`, and `#`, with optional numeric line/column suffixes). Expressions, calls, action selectors, whitespace-bearing inline paths, recognizable command-shaped inline spans, binary and external forms, dynamic inline paths (including `${...}` interpolation), and ambiguous fragments remain manual. Explicit HTML anchors are not parsed: after checking recognizable Markdown headings, an unmatched fragment in a target containing raw HTML AST nodes receives a coverage notice for manual review rather than a missing-fragment finding. HTML inside code examples does not trigger that fallback. Heading fragments target GitHub heading IDs: `github-slugger` processes AST heading text in document order, using one implementation for ASCII, Unicode, and duplicate headings. Image alt text does not contribute to heading IDs. Decoded link fragments are compared verbatim with generated IDs; Unicode content alone does not suppress missing-fragment findings. Inline and reference-style image destinations receive existence and relative-resolution checks, without Markdown-heading fragment checks. Images do not contribute inventory entries or MAP reachability; a navigable link wrapping an image still does.
- `index-completeness` — every bucket index lists each immediate tracked bucket file other than itself exactly once and every entry resolves; committed files are verified rather than regenerated. `scripts/check-doc-conformance.mjs` reports advisory missing bucket indices and missing, duplicate, non-member, or unresolved link-only list entries, explicit `Roadmap doc` entries, and rows under the canonical `Document`, `Doc`, `Item`, or `Record` headers, including reference-style links and non-Markdown members. Only document-level headings delimit index sections; headings nested in blockquotes or lists do not change section boundaries. Link-only list entries may wrap their single link in strong or emphasis formatting; additional prose or links do not qualify. Tables follow the GFM parser’s AST boundaries, including continuation rows without a leading pipe; explanatory prose after a table is separated by a blank line. External URLs in these supported inventory positions are non-members; external prose citations are not inventory entries. Prose lists and citations, directory navigation, `contracts/README.md`, and ambiguous secondary listings remain manual. When no supported inventory is recognized, the analyzer reports incomplete coverage instead of declaring each file missing. MAP reachability follows navigable Markdown links through Git-tracked, contained regular sources; ignored or untracked bridge files do not establish discoverability. The decision-record registry's Deleted records are reviewed manually against Git history with rename detection.
- `harness-boundary` — every glob in the canonical harness table is covered by the repository `.gitignore` policy and has no tracked file below it. `scripts/check-doc-conformance.mjs` reports advisory absent-probe ignore failures, relevant negations in applicable existing parent scopes, tracked leakage, or an incomplete declaration. Trailing-slash declarations cover directory descendants, not a regular file with the same name; basename directory declarations still apply at every depth. It does not create harness paths or implement general glob semantics. Automated coverage reads GFM table nodes and supports canonical harness-table rows with one inline-code glob in the first cell; unsupported rows make coverage incomplete rather than being silently skipped. Unsupported negation forms in applicable repository ignore sources produce incomplete coverage instead of being interpreted by a custom glob matcher; known negation findings, Git probe checks, and tracked-file checks still run. Applicable repository-owned ancestor ignore files are eligible sources; Git decides whether their patterns ignore the probe. Ignore-source eligibility evaluates working-tree policy within the already selected declaration and tracked-path scopes; it does not require those files to be Git-tracked or recursively discover additional untracked scopes.
- `decision-records` — slug format (§8.1); required sections present in order; no `## Status` or `## Amendment` heading; a non-empty `## Decision history` matching the template grammar and the change-summary rule with its provenance exception; `## Rejected alternatives` append-only with its link-repair exception. Method: the manual **Decision-records** item in [documentation-checklists.md](documentation-checklists.md). For a structural migration, the reviewer records the exact compared revisions and verifies preserved decision meaning, rejected-option rationale, history, actual provenance, and any evidenced link-repair, rename, or absorption exception. An intentional change to `## Decision`, `## Rationale`, or `## Rejected alternatives` instead follows the in-place replacement, history, and rejected-alternative rules in §5.7. General documentation checks do not provide ADR conformance or before/after acceptance.
- `entry-point` — `AGENTS.md` stays within its size limit and routes readers by task (§7.6). Method: the Entry-point checklist item and manual count of that file. Linked documents are not counted or loaded unconditionally.
- `structure` — must paths are present in the working tree with the declared type (document paths must be contained regular repository sources; this check does not require Git tracking), every should path is present or has an Accepted deviations entry with both a reason and revisit trigger in that entry’s rendered prose (excluding code, link destinations, image descriptions, and raw HTML), and non-deviable paths are not waived. Nested deviation list items are evaluated independently; an item cannot borrow its path, reason, or revisit trigger from descendant or sibling items. Live lifecycle status lines do not belong in `docs/guidelines/`; the analyzer recognizes literal bold `**Status:**` fields at the start of a rendered line, including list and blockquote containers and Markdown hard breaks, while other lifecycle fields and headings are checked manually. The AST-based check excludes code examples and a sole `<status>` placeholder value; other template forms require manual assessment. `scripts/check-doc-conformance.mjs` reports these advisory structure conditions, non-root `MAP.md`, and exact AFDS avoid-list filenames. Required-section checks count document-level AST headings, including formatted and Setext headings, but exclude headings nested in blockquotes or lists. It does not decide whether a deviation's revisit trigger has occurred.

For changed files, the affected families are checked before merge; the pre-existing gaps listed in §10 are migration work, not findings against a PR that does not touch them. Gardening (§10.1) reviews continuing coverage and whether recurring misses or repository growth now justify promoting a check or adding one. Using a reviewer checklist does not make a failed requirement acceptable.

**Existing checks to reuse:** the link, path, port, and Markdown checks in `npm run validate:docs` and the Documentation Validation workflow; the pre-commit hook in `scripts/hooks/pre-commit`, which runs the path and port checks on commits matching its staged-file filter; and the advisory placeholder, non-ADR heading, and discoverability checks in `npm run check:docs:conformance`. Directory comparisons and `git ls-files` support the current conformance checks for indices and harness paths.

**Further automation candidates,** chosen on the same benefit-against-cost basis: schema/doc cross-reference validation; architecture boundary validation; a check that a diff touching a rule document has a PR title naming the docs or guidelines area.

### 7.5 Soft size and scan limits (recommended)

- `AGENTS.md`: scannable in under 2 minutes; size limit in §7.6; 5–8 top-level sections
- `MAP.md`: compact but useful; at most ten entries per bucket (§5.2)
- module `README.md`: short, operational, local
- module `architecture.md`: focused on ownership, data flow, tricky constraints, and failure modes

### 7.6 Agent entry-point budget

`AGENTS.md` must stay at or below 900 words, counting the complete file. This budget applies only to the entry point; it does not include linked documents. Keep immediate orientation and operating constraints concise, and link to canonical guidance for detail.

Links must state when their guidance is relevant, such as locating code, changing documentation, preparing a commit, or managing a PR. Agents load the sections needed for their current task; there is no unconditional reading list, transitive reading requirement, or aggregate documentation budget. Repository navigation remains in `MAP.md`.

When `AGENTS.md` changes, run `LC_ALL=C POSIXLY_CORRECT=1 wc -w AGENTS.md` in a shell with `wc` available, such as macOS, Linux, or WSL, and record the count in the PR. The C-locale metric counts the whole raw file, including Markdown and comments, with ASCII whitespace separating words. Reviewers also check that task guidance is clear and links resolve. There is no dedicated budget script or CI check.

### 7.7 Requirements and recommendations

A **mandatory rule** is a requirement that must be satisfied before a change can merge. Recommendations guide judgment but do not block merging.

State requirements and recommendations plainly. Keep human verification procedures in the owning checklists and link to real automated checks where useful (§7.4). Do not duplicate their verification inventories beside individual rules.

---

## 8) Writing rules

1. Prefer navigability over completeness at the root.
2. Prefer links over duplication.
3. Prefer stable responsibility boundaries over ad hoc folder growth.
4. Prefer examples and sequences for integration docs.
5. Prefer machine-readable contracts for interfaces.
6. Prefer narrow docs with clear ownership.
7. Prefer durable decisions over transient chatter.
8. Prefer documentation that helps verification, not just explanation.
9. Durable documents are written in the repository's declared language, named in `CONTRIBUTING.md`. Rules 1 to 8 are preferences; this one is a requirement.
10. When a document describes more than one state layer (persisted lifecycle, transaction or history, runtime lock or executor; in Kiki, the world-model snapshot, unified state, and comms state), name the document that owns each layer before expanding the prose, and use one term per layer.

---

### 8.1 File naming conventions

AFDS recommends predictable, low-ambiguity naming for documentation files.

#### Root-level canonical docs

Use fixed conventional names for globally important root entry documents when they exist:

- `AGENTS.md`
- `MAP.md`
- `README.md`
- `WORKFLOW.md`
- `CONTRIBUTING.md`

`AGENTS.md` and `MAP.md` are canonical root entry documents. `README.md` is optional and, if present, serves as a landing page rather than a canonical source of truth.

`MAP.md` is a root-only filename: no tracked file outside the repository root may be named `MAP.md`, so that the name always means the canonical index.

Use uppercase only for repo-wide entrypoint files that are intentionally special.

#### General naming rule for normal docs

For most documentation files under `docs/` and modules:

- use lowercase `kebab-case`
- use `.md` for prose docs unless another format is required
- keep names short but specific
- prefer stable semantic names over process/history names

Examples:

- `overview.md`
- `runtime-topology.md`
- `voice-pipeline.md`
- `recipient-resolution.md`
- `external-harness-boundary.md`

#### Avoid ambiguous or churn-heavy names

Do not use names like the following:

- `final.md`
- `new-plan.md`
- `notes-v2.md`
- `misc.md`
- `temp.md`

Prefer names that describe enduring responsibility or topic.

#### Reserved conventional names

Use these conventional names consistently when they match intent:

- `README.md` — local entrypoint for a folder or module, and the bucket index for a `docs/` bucket
- `architecture.md` — local design and internal structure for a module
- `overview.md` — high-level entry doc for a doc area
- `index.md` — only if the repo deliberately uses index-style docs in that subtree

#### Numbered sequences

Use numeric prefixes only when ordering carries meaning a reader acts on and the sequence is allocated by one author at a time (for example roadmap phases: `01-foundation.md`, `02-integration.md`). Do not use them for records created by many authors in parallel; a dense counter allocated in branches collides. Do not use numeric prefixes when files are just topic buckets with no meaningful sequence.

#### Decision record slugs

A decision record's filename is its identity. A slug is two to eight lowercase hyphen-separated segments; no dates; no version marker for the record itself (a version that is part of a subject's proper name, such as a protocol's `v2`, is allowed); no release-phase or milestone vocabulary (product and subsystem names are allowed). A slug names the decision *topic* rather than its outcome, so the file survives the decision changing: the filename should stay accurate after replacing `## Decision` with any alternative listed in `## Rejected alternatives`. Prefer `ipc-authentication` over `ipc-auth-token`, and `core-rio-audio-transport` over `dedicated-audio-websocket`.

A slug is stable. When a record needs a new name, rename it with `git mv` in a dedicated PR that repoints every reference, appends a history line `renamed from <old slug>`, and changes nothing else in the record. Git stores no rename metadata: `git log --follow` recovers the old name only while the renamed file stays above Git's default similarity threshold, and this repository squash-merges, so a rewrite in the same PR lands in the same commit as the rename and breaks the trail. Content changes follow in their own PR. Deleting a record and recreating it under a new name is not a rename and is not allowed; a rename never resets `## Decision history`.

#### Dates in filenames

Avoid dates in filenames for active canonical docs unless time is part of the document's identity.

Good uses:

- archives
- release notes
- incident reports
- meeting records if your repo intentionally stores them

Do not use dates for enduring architecture/spec/guideline documents that should remain stable over time.

#### Version markers in filenames

Avoid `v2`, `v3`, `final`, or similar filename suffixes for active canonical docs.

Use Git history, decision records, or explicit version fields inside the document instead.

#### Directory-level consistency

Within a given directory, use one naming style consistently.

For example:

- `docs/specs/feature-a.md`, `docs/specs/feature-b.md`
- `docs/arch/overview.md`, `docs/arch/runtime-topology.md`
- `docs/adr/contract-source-of-truth.md`
- `crates/example-module/architecture.md`

**Rule:** Prefer names that help a reader predict the file's purpose before opening it.

---

## 9) Reference Docs

Use standalone reference documents instead of copying template blocks out of AFDS itself.

- Decision record template: [decision-record-template.md](decision-record-template.md)
- Module doc template: [module-doc-template.md](module-doc-template.md)
- Roadmap item template: [roadmap-item-template.md](roadmap-item-template.md)
- Tech debt template: [tech-debt-template.md](tech-debt-template.md)
- Review and gardening checklists: [documentation-checklists.md](documentation-checklists.md)

---

## 10) Gardening policy for existing repos

Repositories adopting AFDS from an already-populated codebase may require a dedicated **migration pass**: renaming decision records to slugs, removing status fields and guideline status lines, building bucket indices, declaring harness directories and verification coverage, and marking mandatory rules.

That migration work lands in pull requests. This document states the target; Git history and the associated pull requests record policy changes.

AFDS defines the **target steady-state standard** and the **ongoing gardening expectations** after adoption, not the full migration playbook.

### 10.1 Ongoing gardening policy

After adoption, documentation should be maintained through continuous small maintenance in normal feature and refactor PRs.

Recommended ongoing gardening activities:

- keep `AGENTS.md` small and navigational; prune root documents when they grow or their purpose changes, moving detail downward rather than deleting it
- update `MAP.md` and the owning bucket index whenever files or directories move
- add or update the decision record for the topic when a durable decision is made or changes
- delete any decision record that no longer applies. Normally the PR that makes a decision obsolete deletes its record; this gardening step is the fallback for records that were missed
- when a mandatory rule lacks verification, provide a check or tracked reviewer checklist; track deferred automation with an owner and a concrete completion condition
- review affected §7.4 coverage when rules or checks change: recurring misses, review effort, or repository growth may justify new automation, and a check that no longer pays for itself may be retired while preserving coverage
- review affected "Accepted deviations" when their assumptions or revisit conditions change; a deviation whose condition has been met is a finding
- update `docs/tech-debt/` when structural debt is discovered, reprioritized, or removed after resolution
- add module docs only when a module becomes complex enough to justify them
- capture tricky behavior in module docs, `docs/arch/`, `docs/knowledge/`, or `docs/harness/` based on ownership
- reclassify or delete files that still live in repo-local retirement buckets until those buckets disappear
- remove or merge stale docs that no longer have clear ownership
- keep examples, contracts, and tests aligned in the same PR
- periodically run and fix doc validation checks

**Rule:** After adoption, gardening should happen incrementally in normal feature and refactor PRs rather than through repeated large cleanup projects.

---

## 11) Maintenance

This document states the current repository policy. Git history and associated pull requests record changes and their rationale; AFDS has no separate release version or embedded changelog. Policy changes follow the same-PR documentation and verification requirements in §7.2.

Review affected guidance when implementation, policy, or operating assumptions change. Track deferred work with an owner and a concrete completion condition. Set a deadline only when a specific risk or dependency calls for one; there is no default review interval or automatic expiry.

---

## 12) Summary

AFDS treats the repository as a durable, navigable system of record. Every bucket has one index, every interface has one authoritative artifact, and every decision topic has one living record. Every mandatory rule names how it is verified, and the code is the fact when a document disagrees with it.
