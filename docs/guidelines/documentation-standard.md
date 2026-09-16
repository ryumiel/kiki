# Agent-Friendly Documentation Standard (AFDS v3)

**Version:** 3.0 · **Changelog:** §11.1\
**Applies to:** Any code repository where AI agents and humans must reliably discover architecture, contracts, operating constraints, and verification paths. This copy is Kiki's: where a rule needs a repository-specific value, the value given is Kiki's.\
**Goal:** Make repository knowledge discoverable, durable, low-rot, and legible to both humans and agents.

---

## 1) Why AFDS v3 exists

AFDS v2 and the project management model were accepted for this repository on 2026-09-10. A documentation audit run the same day and reconciled the next found that most of the drift it recorded came from rules v2 did not state, or stated without saying how they were checked:

- Hand-copied lists of commands, environment variables, event channels, and config keys had drifted from the code across the architecture, desktop, tools, and roadmap documents. Nothing said whether the document or the code was the fact, and nothing said such lists should be links.
- `docs/adr/README.md` and `MAP.md` both listed decision records by hand. One record said `Accepted` in its body and `Proposed` in the index. No script read either status.
- Guideline documents carry `Status: Proposed` or `Status: Draft` lines with no vocabulary and no promotion step; the v2 standard itself said `Proposed` while CI enforced its path checks.
- `AGENTS.md` was inside its 400 to 900 word budget, and the documents it tells every reader to load first total about 31,000 words by `wc -w` (the documents its index links, measured before this standard landed; about 40,000 once this standard and its companions grew).
- The harness boundary document names a harness directory that no longer exists and declares none of the directories in use.
- One decision record moved a documentation source of truth (Rust types for code-originated contract shapes) without §5.6 saying so; a reader of §5.6 could not find the exception.
- Every binding rule was enforced by reviewer attention alone, and the audit could not tell an enforced rule from a stated one.

v3 answers each of these; §11.1 records what changed, section by section. The bucket set, the core principles, and the document structure of v2 stay.

This version adapts lessons from a sibling repository's operation of v2, read item by item; the rules below are Kiki's own, and this document is not pinned to that repository's standard.

AFDS v3 is a **repository legibility standard**, not a task-planning standard. The migration of existing files to v3 is planned outside this document (§10).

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
   - Repository rules and declarations (commit and PR policy, language, release cycle, issue tracker, verification reviewer) → `CONTRIBUTING.md`
4. **Contract-first interfaces:** cross-module interfaces are authoritative and machine-readable, and each is registered under the tier that says which artifact wins (§5.6).
5. **Progressive disclosure:** agents should start from a small stable entry point, then load deeper docs only when needed.
6. **Docs close to change:** local/module-specific knowledge should live near the module when possible.
7. **Mechanical anti-rot:** wherever possible, correctness of docs and structure should be enforced by scripts, CI, or lint rules.
8. **Durable repo knowledge only:** the repository stores durable knowledge, not ephemeral run-state owned by an external harness.
9. **Enforce or declare:** every binding rule names its verification, or is explicitly advisory (§7.7). This standard's own rules are marked the same way. *(Reviewed: documentation checklist "rule changed")*
10. **In force only:** every rule and decision on the default branch is in force. Proposals, drafts, and replaced text live in pull requests and git history, not in lifecycle labels on guideline documents or decision records, and not in retained files. A priority field in a tech-debt entry, a roadmap item's status in `docs/roadmap/`, a specification's status marker in `docs/specs/`, and transition state described in an architecture document are not lifecycle labels. *(Reviewed: documentation checklist "structure"; automation per §7.4)*
11. **Documentation process is governed here; system decisions are governed in `docs/adr/`.** This standard governs documentation structure and process, including the decision-record process (§5.7). Decision records govern decisions about the system. A decision record that relocates a documentation source of truth amends this standard in the same PR (§11), so the exception is stated where a reader looks for the rule. *(Reviewed: documentation checklist "AFDS changed")*

---

## 3) What AFDS v3 explicitly does **not** do

AFDS v3 does **not** require in-repository task plans.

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

The repository declares its harness working directories as an explicit list of gitignore globs in [docs/harness/external-harness-boundary.md](../harness/external-harness-boundary.md) (for example `.ephemeral/`). Declared paths are never tracked. *(Reviewed: documentation checklist "harness-boundary"; automation per §7.4)*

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
- `CONTRIBUTING.md` — the repository-rules document: commit and PR policy, hook usage, and the repository's declarations (language, release cycle, issue tracker, verification reviewer)

Your repository **may** have:

- `docs/knowledge/` — Kiki-authored integration knowledge about external systems the repo does not own; copied upstream or vendor material sits under `docs/knowledge/references/` (§5.11A)
- `docs/tools/` — operator guides for the command-line tools this repository ships (§5.12)
- `docs/ci/` — the CI pipeline's architecture and operating notes (§5.12)
- `README.md` — optional root landing page for first-visit context; helpful but not canonical for navigation or repo truth
- per-module breadcrumb docs — for major modules only
- `docs/generated/` — only when a generator exists in the repo and CI checks freshness
- `tests/e2e/` — when the repo keeps end-to-end scenarios at the root rather than beside the component they exercise
- `INDEX.json` or similar — only if generated from the buckets it indexes

**Accepted deviations.** A repository lists, under an "Accepted deviations" heading in `MAP.md`, any "should" path it intentionally does not have. Each entry states why the path is absent and the condition under which it is revisited (a trigger, not a date). A listed deviation is not a gardening finding. An unlisted missing "should" path is a finding, and so is a listed deviation whose revisit condition has been met. A "should" path that a binding rule elsewhere in this standard requires (`docs/adr/` for §5.7, `docs/harness/` for §3, `CONTRIBUTING.md` for §7.4, §8, and §11) cannot be listed as a deviation. A repository with no deviations says so under the heading. The quarterly pruning pass (§10.1) reviews the list. A repository missing a **must** path is not conformant. *(Reviewed: documentation checklist "structure"; automation per §7.4)*

**Legacy note:** AFDS v3 does not define generic `docs/design/`, `docs/archive/`, `docs/references/`, or `/.context/` buckets. If a repo already has them, treat them as retiring migration leftovers: do not add new entries, and reclassify or delete contents until the buckets disappear. Copied reference material belongs under `docs/knowledge/references/`. *(Reviewed: documentation checklist "legacy bucket file touched")*

---

## 5) Document responsibilities

### 5.1 `AGENTS.md` (root, canonical)

**Purpose:** Let an agent or new engineer orient within minutes.

**Must include:** *(Reviewed: documentation checklist "root workflow changed")*

- one-paragraph repo overview
- golden path / end-to-end flow
- minimum run / test / debug commands
- top-level repo map: the top-level buckets with one line each; the answer to "where is X?" stays in `MAP.md`
- links to `MAP.md` and the most-used docs, in a block marked as required reading (§7.6)

**Must not include:** *(Reviewed: documentation checklist "root workflow changed")*

- exhaustive subsystem detail
- long troubleshooting sections
- deep implementation notes
- duplicated contract descriptions
- historical planning logs
- a second question-to-file index that competes with `MAP.md`

**Rules:**

- `AGENTS.md` is a navigator, not a knowledge dump; the lists above are the rule.
- Its run, test, and debug command lists are the repository's representative command table. A PR that adds, removes, or renames a root-level command those lists carry updates them in the same PR (§7.2). This is the one hand-kept enumerable list that §7.1 exempts from the subset sentence, because this same-PR rule keeps it current. *(Reviewed: documentation checklist "root command changed")*
- It declares the read-set budget and marks its required-reading block (§7.6). *(Reviewed: documentation checklist "read-set"; automation per §7.4)*

**Soft constraint:** `AGENTS.md` should be scannable in under 2 minutes.

**Concrete structural limits (recommended):**

- roughly 400–900 words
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

**Must not include:** *(Reviewed: documentation checklist "storage by scope")*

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

- If files move, `MAP.md` and the owning bucket index are updated in the same PR. Stale Markdown links fail `npm run validate:docs`; missing entries are reviewed. *(Reviewed: documentation checklist "MAP.md changed")*
- `MAP.md` is the canonical index. Any other question-to-file index in the repository is a duplicate source of truth (§7.1). *(Reviewed: documentation checklist "MAP.md changed")*
- `MAP.md` links to each bucket's index and names at most ten entries per bucket that a reader most often needs. It never carries a bucket's full listing. *(Reviewed: documentation checklist "MAP.md changed")*
- A **bucket** is a top-level directory under `docs/` that §4 or §5 names. A bucket index (`docs/adr/README.md`, `docs/specs/README.md`, `docs/guidelines/README.md`, and similar) is a committed, hand-maintained file that lists exactly the bucket's files other than itself. Verification compares the listing with the directory; nothing generates the index in CI, because a commit must be complete on its own. *(Reviewed: documentation checklist "index-completeness"; automation per §7.4)*
- A local script may write the committed file: the committed file is the artifact, and the check reads it rather than regenerating it. "No generated artifacts" in this standard means no reliance on uncommitted or CI-produced output as a source of truth; a check that regenerates committed files and fails on a diff (`npm run validate:tsrs`, `generate:contracts -- --check`) is the accepted pattern. *(Reviewed: documentation checklist "contracts changed")*
- A second listing of the same bucket anywhere in the repository is not allowed. `contracts/README.md` is a tier registry that names members by pattern, not a bucket index; §5.6 governs it. *(Reviewed: documentation checklist "index-completeness"; automation per §7.4)*
- `MAP.md` carries the "Accepted deviations" list (§4). *(Reviewed: documentation checklist "accepted deviation listed")*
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

**Rule:** System-wide structure belongs here, not in `AGENTS.md`. *(Reviewed: documentation checklist "storage by scope")*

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

**Rule:** Specs describe intended behavior, not implementation detail. *(Reviewed: documentation checklist "storage by scope")*

**Clarification:** If a document defines intended behavior, goals, constraints, or success criteria, it belongs in `docs/specs/`. If it describes current system shape or module boundaries, it belongs in `docs/arch/`. If it records a decision with cross-module or long-lived consequence and its rationale, it belongs in `docs/adr/`; a module-local decision belongs in that module's docs.

---

### 5.5 `docs/ipc/` (protocols & integration)

**Purpose:** Make cross-module communication unambiguous.

**Must include:** *(Reviewed: documentation checklist "contracts changed")*

- human-readable overview
- links to authoritative contracts
- real payload examples
- request/response or event sequences
- invariants and compatibility notes

**Must not do:** *(Reviewed: documentation checklist "contracts changed")*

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

The rationale for the split between code-originated and data-originated sources of truth is the decision record [adr-020-contract-source-of-truth.md](../adr/adr-020-contract-source-of-truth.md); the remaining tiers are documentation classifications defined here, and the registry holds the current assignment of artifacts to tiers.

**Rules:**

- Contracts are machine-readable. Cross-module interfaces belong here. *(Reviewed: documentation checklist "contracts changed")*
- Every registered contract names its tier in `contracts/README.md`; a new contract artifact is registered in the PR that adds it. *(Reviewed: documentation checklist "contracts changed")*
- Machine-readable beats companion Markdown for the shape it covers. A local mirror that disagrees with its upstream is the defect. Two local artifacts that claim the same shape are reconciled in the same PR. *(Reviewed: documentation checklist "contracts changed")*
- Contract changes update related docs, examples, generated code, and tests in the same PR. *(Enforced by: the contract and codegen checks in `.github/workflows/ci.yml` (`generate:contracts -- --check`, `validate:contracts`, `validate-intent-contracts.mjs`, and the ts-rs binding drift diff over the committed exports in `desktop/src/contracts/`), also run locally by `npm run validate:local`, for the artifacts those checks name in their own input lists and the schemas a Rust or Rio test compiles; every other artifact, and all prose and examples, reviewed under documentation checklist "contracts changed")*
- Prose documents link to contracts instead of duplicating them (§7.1). *(Reviewed: documentation checklist "contracts changed")*

---

### 5.7 `docs/adr/` (decision records)

**Purpose:** Preserve the current decision, its durable "why", and the alternatives it rejected, for choices with cross-module or long-lived consequence. The bucket keeps its name; "ADR" still means a record of an architecture decision.

**Model:** one living record per decision topic. The body is always the current decision. When the decision changes, the record changes in place, the change is logged in one line inside the record, and the option it abandoned is appended to the rejected list. Git history holds the diff; the record holds the narrative.

**Should this record exist?** Two tests, both *(Advisory)*: someone outside the owning module has to live with the choice; and a newcomer would plausibly re-propose a rejected option. Two "no" answers mean no record.

**Use for:**

- architecture and boundary decisions
- technology adoption or removal
- schema evolution policy
- tradeoffs whose rejected alternatives a future reader must know

**Do not use for:** *(Reviewed: documentation checklist "storage by scope")*

- implementation choices owned by one module (crate or type names, file layout, internal APIs); these belong in module docs
- anything a spec or contract owns; the record links to it and never restates it
- task notes, brainstorming without an outcome, execution status

**Required sections,** in this order: an H1 naming the topic as a noun phrase, `## Context`, `## Decision`, `## Rationale`, `## Rejected alternatives`, `## Consequences`, `## Decision history`. No other H2 is required; `## Related` is permitted as the last section. The template is [decision-record-template.md](decision-record-template.md). *(Reviewed: documentation checklist "decision-records"; automation per §7.4)*

**Rules:**

- **Identity is the slug.** Files are named `docs/adr/<slug>.md` with no numeric prefix (§8.1). A slug is stable; a rename follows §8.1. *(Reviewed: documentation checklist "decision-records"; automation per §7.4)*
- **One topic per record.** Two records share a topic if either `## Decision` cannot be applied without reading the other; decisions that can change independently are separate records. *(Advisory)*
- **Absorption.** When one record absorbs another, the absorbing record appends the absorbed record's history lines verbatim plus one provenance line `absorbed <slug>`, and the absorbed record is deleted and listed in the same PR (below). Copied and provenance lines do not count against the one change-summary line the edit rule below requires. *(Reviewed: documentation checklist "decision record deleted or renamed")*
- **No status field.** A record on the default branch is in force (§2 principle 10). A record may merge ahead of the code that implements it; `## Consequences` states what is not yet true and the implementing PR removes that clause. There is no `Proposed` (proposals are PRs), no `Superseded` (a replaced decision is an edit to its topic record), and no `Retired` (an obsolete record is deleted). *(Reviewed: documentation checklist "decision-records"; automation per §7.4)*
- **Replacing a decision.** If the new decision answers the same question the record already answers, edit the record in place: the decision it held moves to `## Rejected alternatives` with the date and the reason it was abandoned, the body states the new decision, and one history line is appended. If the question itself has changed, or another record absorbs the topic, delete the record and list it (next rule). The topic test above decides between the two. *(Reviewed: documentation checklist "decision record changed")*
- **Obsolete records are deleted and listed.** When a decision stops applying or its record is replaced, the PR that makes it obsolete deletes the record and discloses the deletion first in its summary (§7.2). The same PR adds one line to the "Deleted records" list in `docs/adr/README.md`: slug, title, date, PR, why, and the successor slug or "none". If another record absorbs the decision, that record also appends a history line containing the deleted slug verbatim. Git history keeps the deleted text; the README explains how to reach it. Gardening deletes and lists any obsolete record that was missed (§10.1). *(Reviewed: documentation checklist "decision record deleted or renamed"; dangling Markdown links fail `npm run validate:docs`, and citations outside Markdown are reviewed under `links-and-paths`)*
- **Partial replacement splits the record.** When only part of a decision is replaced, the surviving part moves to its own topic record in the same PR, and each record's history line names the other slug. *(Reviewed: documentation checklist "decision record changed")*
- **Edit in place; log structural edits.** A PR that edits `## Decision`, `## Rationale`, or `## Rejected alternatives` appends exactly one new change-summary line to `## Decision history`: date, what changed, why, and the PR link. Provenance lines (`absorbed <slug>`, `renamed from <slug>`) and history copied from an absorbed record are additional and exempt from the count. Edits confined to `## Context`, `## Consequences`, links, or formatting need no line. The body already reflects the change; the line is a log entry, not a patch. The intent is that any change to what a reader concludes leaves a line; the section rule is the checkable proxy. *(Reviewed: documentation checklist "decision record changed"; automation per §7.4)*
- **Rejected alternatives are append-only.** Each entry names the option, why it was rejected or abandoned, and the date. Entries are never edited or removed, with one exception: when a linked record is renamed or deleted, the link destination is repointed (§8.1 rename procedure) while the option, reason, and date stay as written. When a rejected option is adopted again, its entry stays, the option it displaces gets a new entry, and the history line records the reversal. This is what lets a reader reconstruct a reversal from one file. *(Reviewed: documentation checklist "decision record changed")*
- **No amendment blocks.** The body is never a base plus patches a reader must apply mentally. *(Reviewed: documentation checklist "decision-records"; automation per §7.4)*
- **Link, never restate.** Shape and behavior live in `contracts/` and `docs/specs/`; the record cites them. *(Advisory; litmus test in the template)*
- **Citation form.** Inside Markdown, link the file. Outside Markdown (source comments, configuration, scripts), cite the record by its repository path `docs/adr/<slug>.md`. Because the record is edited in place, a citation stays correct when the decision changes. *(Reviewed: documentation checklist "links-and-paths"; automation per §7.4)*
- **A record that relocates a documentation source of truth amends this standard in the same PR** (§2 principle 11). The record holds the system rationale; this standard holds the documentation rule. *(Reviewed: documentation checklist "AFDS changed")*
- **Registry.** `docs/adr/README.md` is hand-maintained and complete. It holds the listing of every record with its title or a one-line summary, alphabetically by slug; a "Deleted records" list (slug, title, date, PR, why, successor or "none"); and a short "Finding deleted or renamed records" guide giving the git commands that list deletions under the folder, follow a file through renames, and print a deleted file's last content from its parent commit. Recency needs no list; `git log -- docs/adr/` answers it. Nothing generates the file. *(Reviewed: documentation checklist "index-completeness"; automation per §7.4)*

---

### 5.8 `docs/roadmap/` (direction, not live plans)

**Purpose:** Describe roadmap direction, roadmap items, and sequencing.

**May include:**

- phases
- roadmap items or other target outcomes
- dependencies between roadmap items
- exit criteria for major stages

**Must not become:** *(Reviewed: documentation checklist "storage by scope")*

- a live task tracker
- a duplicate of external harness plans
- a storage area for completed phase history or retired planning docs

**Rule:** `docs/roadmap/` stays forward-looking. Once a roadmap item stops guiding active work, fold any durable conclusion into owned docs and delete the stale standalone plan. *(Reviewed: documentation checklist "storage by scope")*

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

**Rule:** Keep debt explicit and discoverable while it is active. When debt is resolved, delete the debt record rather than keeping a resolved-debt archive in `docs/tech-debt/`. If the resolution produced durable decisions, behavior changes, constraints, or maintenance guidance that are not obvious from code alone, update the owning docs in the same change. *(Reviewed: documentation checklist "tech debt")*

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

- Move stable guidance here when `AGENTS.md` starts getting crowded. *(Advisory)*
- Guideline documents carry no lifecycle status line. A guideline is in force once merged; drafts live in pull requests. A version line, as this standard carries, is not a lifecycle label, and a placeholder status line inside a template for another bucket's documents (the roadmap item template, for example) is part of the template, not a lifecycle line of the guideline. *(Reviewed: documentation checklist "structure"; automation per §7.4)*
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

**Must not include:** *(Reviewed: documentation checklist "storage by scope")*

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

**Copied reference material.** Copied upstream or vendor material (API references, protocol snapshots) may be kept under `docs/knowledge/references/`. It is never canonical for repository behavior; the subfolder's `README.md` labels it as copied. Kiki-authored knowledge about the same system stays at the bucket's top level. *(Reviewed: documentation checklist "storage by scope")*

**Must not become:** *(Reviewed: documentation checklist "storage by scope")*

- a shadow architecture tree
- a shadow specs tree
- a dumping ground for uncategorized notes
- a generic appendix bucket for internal design work
- an archive of decision-shaping research once the important result has been merged into owned docs

**Rule:** Use `docs/knowledge/` only for Kiki-authored external integration knowledge and, under `references/`, copied material about those systems. Internal tricky logic belongs in module docs if one module owns it, in `docs/arch/` if it crosses module boundaries, and in `docs/harness/` when it is really a harness or environment assumption. Stale or superseded investigations should be merged upward and the standalone note deleted once its durable result lives in owned docs. *(Reviewed: documentation checklist "storage by scope")*

---

### 5.12 `docs/tools/` and `docs/ci/` (Kiki-defined buckets)

Kiki defines two buckets the generic layout does not. Each takes one complete index (`README.md`) like every other bucket (§5.2).

**`docs/tools/` — operator guides for shipped command-line tools.**

- **Purpose:** how a person or agent runs a tool this repository ships: invocation, preconditions, safety checks, and recovery.
- **Use for:** per-tool runbooks; live-test procedures that drive an external system from a shipped tool.
- **Must not include:** the tool's architecture (module docs); contributor flow (`WORKFLOW.md`); knowledge about the external system itself (`docs/knowledge/`). *(Reviewed: documentation checklist "storage by scope")*
- **Rules:** a tool doc states trigger, preconditions, steps, verification, and recovery, in that order *(Advisory)*. When a tool's subcommands, flags, defaults, or safety behavior change, its doc changes in the same PR (§7.2). Enumerable facts (subcommands, flags) are linked to the source or to the tool's help output rather than restated (§7.1). *(Reviewed: documentation checklist "tool or CI doc changed")*

**`docs/ci/` — CI pipeline architecture and operating notes.**

- **Purpose:** how the CI workflows are structured, why, and what to do when a job misbehaves.
- **Use for:** pipeline topology and job dependencies; caching and bandwidth strategy; failure triage notes.
- **Must not include:** the workflow definitions themselves (`.github/workflows/`, which the docs link to); repository-wide verification policy (§7.4, with the reviewer declared in `CONTRIBUTING.md`). *(Reviewed: documentation checklist "storage by scope")*
- **Rules:** when a workflow changes shape (jobs added, removed, reordered, or re-gated), `docs/ci/` changes in the same PR (§7.2). *(Reviewed: documentation checklist "tool or CI doc changed")*

A bucket for deployment runbooks (`docs/ops/`) is not defined here: Kiki ships desktop and command-line binaries and operates no deployment. If a deployment runbook is ever needed, add the bucket with its own §5 section and a §11.1 line.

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

**Rules:** *(Reviewed: documentation checklist "module docs")*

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

If something is authoritative, it must live in exactly one place. *(Reviewed: documentation checklist "storage by scope")*

At minimum:

- agent entry point → `AGENTS.md`
- navigation index → `MAP.md`
- interfaces → `contracts/`; the authority tier of each interface → `contracts/README.md`
- decisions → `docs/adr/<slug>.md`, one record per topic
- current system architecture overview → `docs/arch/`
- contribution flow → `WORKFLOW.md`
- repository rules and declarations → `CONTRIBUTING.md`

**Code is the fact.** When a document and the code disagree about what the system does, the document is the defect: fix the document, or fix the code and say in the PR that the document was right. A document never wins by being older or more detailed. *(Reviewed: documentation checklist "code is the fact")*

**Link enumerable code facts; do not restate them.** Lists of commands, subcommands, event channels, environment variables, config keys, enum variants, struct fields, ports, and crate or package dependencies are enumerable from the code. A document links to the owning source file, to the generated index, or to the command that prints the list; it does not hand-copy the list. A short representative subset is allowed when the sentence says it is a subset and links to the full set. *(Reviewed: documentation checklist "enumerable facts linked")*

**Checks are code.** A script, hook, workflow, or lint is code for this section: what it checks is defined by its own source, file list, or path filter. A §7.7 marker, a registry entry in `contracts/README.md`, or a §10 item names the check or artifact that holds the authority and does not copy its file list, path filter, or accepted inputs; where the sentence needs the scope, it links to the list that defines it. It may state which part of a requirement the check does not verify and how that part is reviewed, because that gap is the document's own fact. When no artifact holds the authority for a fact a document needs (an artifact with no tier, a fixture with no stated generator, a check that is itself wrong), the PR decides or fixes it in the owning place instead of describing around the gap. *(Reviewed: documentation checklist "code is the fact")*

### 7.2 Same-PR update rules

A PR must update docs when it changes: *(Reviewed: documentation checklist, Documentation Impact Gate)*

- interfaces or contracts, and the tier registry when an artifact is added or reclassified
- a decision with cross-module or long-lived consequence, made or changed: the topic record is added or edited (§5.7)
- major file paths or directory layout (`MAP.md` and the owning bucket index)
- module boundaries
- externally visible behavior
- run, test, or debug procedures, including root-level commands that `AGENTS.md` lists
- tricky logic requiring new local context
- a shipped tool's subcommands, flags, defaults, or safety behavior, or a CI workflow's shape (`docs/tools/`, `docs/ci/`)
- anything that makes a decision record's `## Decision` or `## Consequences` untrue: if the decision's subject is preserved, edit in place with a history line; if the subject itself is replaced, delete the record, list it under Deleted records, and create the new topic record in the same PR

**Rule changes are their own subject.** A PR that changes a rule in `AGENTS.md`, `CONTRIBUTING.md`, or `docs/guidelines/` states that change as its subject, or leaves it out. Stating it means a title scope naming the docs or guidelines area, with the change listed first in the summary. Rule changes do not ride on feature PRs. *(Reviewed: documentation checklist "rule change is the PR subject")*

**Record changes are disclosed.** A decision-record edit or deletion follows the same rule unless the PR's own code change makes it necessary under the list above. A causally required record change rides in that PR and is disclosed first in the summary and in the PR template's Documentation Impact section, naming the record and whether it was edited, deleted, or replaced. A record change with no such cause is its own PR. *(Reviewed: documentation checklist "record change disclosed")*

**A rule change updates its verification.** A PR that adds, loosens, or removes a binding rule updates the rule's check or checklist item in the same PR, or updates the rule's §7.7 marker to say why no check exists. *(Reviewed: documentation checklist "rule changed")*

### 7.3 Review checklists

Use [documentation-checklists.md](documentation-checklists.md) for the quick review checklist and gardening checklist. AFDS defines the policy; the checklist doc is the fast operational lookup, and it holds every item a `Reviewed:` marker in this document cites.

### 7.4 Verification coverage

Six verification families name what must be checked. Each family has a target check in this repository's scripts, listed below; a check ships warn-only and is promoted to failing one release cycle (§11) after it lands. Until a family's check covers a requirement, the documentation checklist item of the same name covers it. *(Reviewed: documentation checklist "verification coverage")*

**Declared coverage.** The family list below is this repository's declaration of how each family is verified: each entry names the target check and what that check does not yet cover, and the checklist item of the same name covers the rest. `CONTRIBUTING.md` declares who reviews; when a check runs is defined by the hook and workflow that run it. A family that does not apply states why and what change would make it apply. No table or registry elsewhere duplicates this list. *(Reviewed: documentation checklist "verification coverage")*

Reuse existing checks first, and automate a recurring, concrete failure when the review work and errors it avoids justify implementing, tuning, and maintaining the check. A tracked reviewer checklist is a valid verification method while a check is pending or where automation costs more than it saves; it has no automatic expiry merely because it is manual. A binding rule with neither a mechanical check nor a tracked checklist item needs the time-limited §7.7 marker. An advisory label cannot waive a requirement of this standard. *(Reviewed: documentation checklist "verification coverage")*

**Verification families and target checks:**

- `links-and-paths` — every Markdown link resolves relative to its file, with no root-relative or `../`-stripping fallback; every path in inline code in any tracked text file resolves, excluding a path the sentence marks as illustrative, external, or absent; every `docs/adr/<slug>.md` citation resolves. Target: `scripts/validate-doc-paths.mjs`, which today checks Markdown links only and still accepts root-relative and `../`-stripped resolutions.
- `index-completeness` — every bucket index lists exactly the bucket's files other than itself and every entry resolves; the decision-record registry's Deleted records list has an entry for every file deleted under `docs/adr/` in history (rename detection on); committed files are verified, never regenerated as a replacement. Target: a new script.
- `harness-boundary` — every declared harness glob is gitignored and `git ls-files` returns nothing under it. Target: a new script over the declared list.
- `decision-records` — slug format (§8.1); required sections present in order; no `## Status` or `## Amendment` heading; a non-empty `## Decision history` matching the template grammar and the change-summary rule with its provenance exception; `## Rejected alternatives` append-only with its link-repair exception. Target: `scripts/check-doc-conformance.mjs`, which today expects the pre-v3 heading set and is advisory.
- `read-set` — the marked required-reading set from `AGENTS.md` is within the declared budget (§7.6). Target: `scripts/check-required-reading.mjs`, which validates the bounded graph and raw-byte metric advisory; reviewers retain declaration alignment and meaningful conditional-route review.
- `structure` — must paths present; each should path present or listed under "Accepted deviations"; no lifecycle status line in `docs/guidelines/` documents (template placeholder lines excepted); no file named `MAP.md` outside the repository root; no filename from the §8.1 avoid list. Target: `scripts/check-doc-conformance.mjs`.

For changed files, the affected families are checked before merge; the pre-existing gaps listed in §10 are migration work, not findings against a PR that does not touch them. Gardening (§10.1) reviews continuing coverage and whether recurring misses or repository growth now justify promoting a check or adding one. Using a reviewer checklist does not make a failed requirement acceptable. *(Reviewed: documentation checklist "verification coverage")*

**Existing checks to reuse:** the link, path, port, and Markdown checks in `npm run validate:docs` and the Documentation Validation workflow; the pre-commit hook in `scripts/hooks/pre-commit`, which runs the path and port checks on commits matching its staged-file filter; the advisory heading and placeholder checks in `npm run check:docs:conformance`; and the advisory required-reading graph check in `npm run check:docs:read-set`. Directory comparisons and `git ls-files` cover indices and harness paths without new infrastructure until the scripts land.

**Further automation candidates,** chosen on the same benefit-against-cost basis: schema/doc cross-reference validation; architecture boundary validation; a check that a diff touching a rule document has a PR title naming the docs or guidelines area; a check that each binding-list line carries a §7.7 marker; a check that a diff touching §4–§7 of this standard also touches §11.1.

### 7.5 Soft size and scan limits (recommended)

- `AGENTS.md`: scannable in under 2 minutes; roughly 400–900 words; 5–8 top-level sections
- `MAP.md`: compact but useful; at most ten entries per bucket (§5.2)
- module `README.md`: short, operational, local
- module `architecture.md`: focused on ownership, data flow, tricky constraints, and failure modes

### 7.6 Read-set budget

The unconditional read set from the agent entry point ("read these before making changes") has a declared budget. `AGENTS.md` declares exactly one top-level `Read-set budget: <positive integer> words.` paragraph, at most 20,000, and exactly one marked block. A marked block uses own-line `<!-- required-reading:start -->` and `<!-- required-reading:end -->` comments and contains a flat unordered list whose items begin with a hyphen and one space. Every item has one inline link and is exactly a bare required link, a `Navigation:` item followed by one index link, a `Reference:` item followed by one citation link, or an `If <nonempty condition>:` item followed by one document link, with an optional trailing period. Each link destination is a repository-relative Markdown path, interpreted by the Markdown parser (including angle brackets, character references, and escaped or balanced parentheses); link titles are not supported. Extra prose, nested items, reference links, and other block content are invalid. Bare links are required edges; the other forms are excluded. Marker examples inside fenced or inline code are inert. A transitive document with no marked block is a leaf. The set follows only required edges transitively through the same blocks, resolving repository-local Markdown files relative to their containing document; fragments are allowed, components are percent-decoded once, and queries, schemes, absolute paths, backslashes (including percent-encoded backslashes), malformed percent escapes, non-Markdown files, and outside-root targets are invalid. Required-reading paths must not contain symlink files or directories, and `AGENTS.md` must not be a symlink. Each real file is counted once and cycles terminate; excluded links are syntax-checked only and are not inspected for symlinks or opened. The check counts whole original file buffers, including Markdown syntax and comments, with delimiters only `09`–`0D` and `20` hexadecimal: `LC_ALL=C POSIXLY_CORRECT=1 wc -w <file>` is the reproducible reference. Unicode spaces do not split words under this byte metric. Malformed declarations, blocks, items, paths, encoding, or missing targets report `INCOMPLETE`; a complete graph is `PASS` within budget or `OVER_BUDGET` otherwise. These findings exit zero during advisory rollout; unusable CLI/root/entry inputs exit two. *(Reviewed: documentation checklist "read-set"; automation per §7.4)*

### 7.7 Rule enforcement declaration

A **binding rule** is a rule whose violation a reviewer would require changed before merge. It appears in the agent entry point's decision lists, in a root hard-rules list, or as a directive in a `docs/guidelines/` document; the modal verbs Must, Must not, Never, and Always are a lint heuristic for finding them, not the definition. Each binding rule ends with one marker, in parentheses:

- `(Enforced by: <target>)` — a script, hook, CI job, lint, or branch-protection setting. The target is tracked in the repository, or is a branch-protection setting whose configuration is exported to a tracked file. A hook that runs only inside one author's harness does not qualify on its own; it may be listed in addition to a repository-level check.
- `(Reviewed: <checklist item>)` — a reviewer checks it; the named item exists in a tracked checklist. Every rule the audit found unenforced was reviewer-enforced in name; prefer `Enforced by:` where a check is cheap. A marker may add "automation per §7.4" to say the family is a candidate for a check.
- `(Advisory)` — judgment guidance with no check. An advisory rule must not appear in a Never-do or hard-rules list.
- `(Unenforced until YYYY-MM-DD: <owner role>)` — a binding rule whose verification is not yet in place. The date is at most 90 days from the marker's introduction, or the release cycle the repository declares in `CONTRIBUTING.md` (§11). After the date, gardening (§10.1) gives it a check or checklist item, or rewords it as advisory and moves it out of the binding list.

Non-binding guidance needs no marker. A sentence in a guideline or template that restates a rule marked elsewhere and cites the section that owns it needs no marker of its own; the owning rule's marker covers it. Items in the companion checklist are verification targets, not rules, and carry none. This standard is bound by this section: §7.4 names the verification families, the companion checklist holds the `Reviewed:` items used here, and each binding rule in §3 through §11 carries a marker; the §2 principles are implemented by those rules and carry a marker only where a principle is itself a rule (principles 9 to 11). A marker says `Enforced by:` only when the named mechanical check exists; a family name alone is not an enforcement target. *(Reviewed: documentation checklist "rule changed"; automation per §7.4)*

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
9. Durable documents are written in the repository's declared language, named in `CONTRIBUTING.md`. Rules 1 to 8 are preferences; this one is a requirement. *(Reviewed: documentation checklist "language")*
10. When a document describes more than one state layer (persisted lifecycle, transaction or history, runtime lock or executor; in Kiki, the world-model snapshot, unified state, and comms state), name the document that owns each layer before expanding the prose, and use one term per layer. *(Advisory)*

---

### 8.1 File naming conventions

AFDS v3 recommends predictable, low-ambiguity naming for documentation files.

#### Root-level canonical docs

Use fixed conventional names for globally important root entry documents when they exist:

- `AGENTS.md`
- `MAP.md`
- `README.md`
- `WORKFLOW.md`
- `CONTRIBUTING.md`

`AGENTS.md` and `MAP.md` are canonical root entry documents. `README.md` is optional and, if present, serves as a landing page rather than a canonical source of truth.

`MAP.md` is a root-only filename: no tracked file outside the repository root may be named `MAP.md`, so that the name always means the canonical index. *(Reviewed: documentation checklist "structure"; automation per §7.4)*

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

Do not use names like the following: *(Reviewed: documentation checklist "structure")*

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

Use numeric prefixes only when ordering carries meaning a reader acts on and the sequence is allocated by one author at a time (for example roadmap phases: `01-foundation.md`, `02-integration.md`). Do not use them for records created by many authors in parallel; a dense counter allocated in branches collides. Do not use numeric prefixes when files are just topic buckets with no meaningful sequence. *(Reviewed: documentation checklist "structure")*

#### Decision record slugs

A decision record's filename is its identity. A slug is two to eight lowercase hyphen-separated segments; no dates; no version marker for the record itself (a version that is part of a subject's proper name, such as a protocol's `v2`, is allowed); no release-phase or milestone vocabulary (product and subsystem names are allowed). *(Reviewed: documentation checklist "decision-records"; automation per §7.4)* A slug names the decision *topic* rather than its outcome, so the file survives the decision changing: the filename should stay accurate after replacing `## Decision` with any alternative listed in `## Rejected alternatives`. Prefer `ipc-authentication` over `ipc-auth-token`, and `core-rio-audio-transport` over `dedicated-audio-websocket`. *(Advisory)*

A slug is stable. When a record needs a new name, rename it with `git mv` in a dedicated PR that repoints every reference, appends a history line `renamed from <old slug>`, and changes nothing else in the record. Git stores no rename metadata: `git log --follow` recovers the old name only while the renamed file stays above Git's default similarity threshold, and this repository squash-merges, so a rewrite in the same PR lands in the same commit as the rename and breaks the trail. Content changes follow in their own PR. Deleting a record and recreating it under a new name is not a rename and is not allowed; a rename never resets `## Decision history`. *(Reviewed: documentation checklist "decision record deleted or renamed")*

#### Dates in filenames

Avoid dates in filenames for active canonical docs unless time is part of the document's identity.

Good uses:

- archives
- release notes
- incident reports
- meeting records if your repo intentionally stores them

Do not use dates for enduring architecture/spec/guideline documents that should remain stable over time. *(Reviewed: documentation checklist "structure")*

#### Version markers in filenames

Avoid `v2`, `v3`, `final`, or similar filename suffixes for active canonical docs. *(Reviewed: documentation checklist "structure")*

Use Git history, decision records, or explicit version fields inside the document instead.

#### Directory-level consistency

Within a given directory, use one naming style consistently.

For example:

- `docs/specs/feature-a.md`, `docs/specs/feature-b.md`
- `docs/arch/overview.md`, `docs/arch/runtime-topology.md`
- `docs/adr/contract-source-of-truth.md`
- `crates/example-module/architecture.md`

**Rule:** Prefer names that help a reader predict the file's purpose before opening it. *(Advisory)*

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

Repositories adopting AFDS v3 from an already-populated codebase may require a dedicated **migration pass**: renaming decision records to slugs, removing status fields and guideline status lines, building bucket indices, declaring harness directories and verification coverage, and marking binding rules.

That migration work lands in pull requests; the list below is the tracked record of what remains. This document states the target; §11.1 records when each rule took effect.

**Kiki's migration state at adoption (2026-09-11).** The rules of this standard are in force; the repository-side migration for each item below is pending in dedicated PRs. Until an item lands, the gap is migration work, not a finding against a PR that does not touch the affected files, and the corresponding checklist item reports it as pending:

- decision records carry numeric prefixes, status markers, pre-v3 heading sets (no `## Rationale`, `## Rejected alternatives`, or `## Decision history`), and one amendment block; `scripts/check-doc-conformance.mjs` still expects the pre-v3 headings (§5.7, §8.1)
- `.kiki-dev/dcs-backups/MAP.md` is tracked (§8.1)
- no verification family's target check covers its full definition: `links-and-paths` checks Markdown links only, `decision-records` and `structure` have an advisory target that expects the pre-v3 heading set and matches records by their numeric prefix, and `index-completeness` and `harness-boundary` have no check; the uncovered parts are reviewed by checklist (§7.4)
- `contracts/fixtures/unified-state-full.json` is a committed generated output that no check diffs, and `.gitignore` lists it as not committed (§5.6)
- binding rules outside this standard still lack §7.7 markers in the hard-rules list in `WORKFLOW.md` and directives in `docs/guidelines/` other than this standard and its companion checklist; `module-doc-template.md` and `roadmap-item-template.md` also restate rules without citing the owning section; a file is marked when it is rebuilt to its §5 shape or when a rule in it changes (§7.7)

This list is deleted item by item as the PRs land; the last deletion closes the migration.

AFDS v3 defines the **target steady-state standard** and the **ongoing gardening expectations** after adoption, not the full migration playbook.

### 10.1 Ongoing gardening policy

After adoption, documentation should be maintained through continuous small maintenance in normal feature and refactor PRs.

Recommended ongoing gardening activities:

- keep `AGENTS.md` small and navigational; prune root documents at least quarterly, moving detail downward rather than deleting it *(Advisory)*
- update `MAP.md` and the owning bucket index whenever files or directories move
- add or update the decision record for the topic when a durable decision is made or changes
- delete any decision record that no longer applies. Normally the PR that makes a decision obsolete deletes its record; this gardening step is the fallback for records that were missed *(Reviewed: documentation checklist, Gardening Review Checklist)*
- give a check or checklist item to, or reword as advisory and move out of the binding list, any binding rule whose `Unenforced until` date has passed or whose verification was removed *(Reviewed: documentation checklist, Gardening Review Checklist)*
- review §7.4 coverage quarterly: recurring misses, review effort, or repository growth may justify new automation, and a check that no longer pays for itself may be retired while preserving coverage *(Reviewed: documentation checklist, Gardening Review Checklist)*
- review the "Accepted deviations" list quarterly; a deviation whose condition has been met is a finding *(Reviewed: documentation checklist, Gardening Review Checklist)*
- update `docs/tech-debt/` when structural debt is discovered, reprioritized, or removed after resolution
- add module docs only when a module becomes complex enough to justify them
- capture tricky behavior in module docs, `docs/arch/`, `docs/knowledge/`, or `docs/harness/` based on ownership
- reclassify or delete files that still live in repo-local retirement buckets until those buckets disappear
- remove or merge stale docs that no longer have clear ownership
- keep examples, contracts, and tests aligned in the same PR
- periodically run and fix doc validation checks

**Rule:** After adoption, gardening should happen incrementally in normal feature and refactor PRs rather than through repeated large cleanup projects. *(Advisory)*

---

## 11) Versioning policy

Bump AFDS major version when any of the following changes materially:

- required file/folder set
- canonical ownership rules
- governance / PR update rules
- document boundary model

Do not bump major version for:

- wording improvements
- extra examples
- template refinements that do not change policy

The two lists are judgment guidance for the version bump. *(Advisory)*

Any change to §4, §5, §6, or §7 appends a line to §11.1 in the same PR, whether or not it bumps the version. *(Reviewed: documentation checklist "AFDS changed"; automation per §7.4)*

A **release cycle**, where this standard uses the term, is the period `CONTRIBUTING.md` declares, or 90 days if none is declared.

### 11.1 Changelog

One line per change to the standard, newest version first and sorted by section within a version. Edits this repository made to §5.1A, §5.11, and §5.12 while on v2 (the `README.md`, `docs/knowledge/`, and `docs/references/` sections, the "Kiki-authored" wording) are the v2 baseline and are not listed; their v3 changes are.

| Version | Date | Section | Change |
|---|---|---|---|
| 3.0 | 2026-09-17 | §7.6 | clarify parsed Markdown destinations and reject decoded backslashes |
| 3.0 | 2026-09-17 | §7.6 | reject symlinks in the entry point and required-reading paths; preserve syntax-only excluded routes |
| 3.0 | 2026-09-14 | §7.4, §7.6 | advisory required-reading checker, exact marked-block grammar, raw-byte metric, and retained review coverage |
| 3.0 | 2026-09-11 | header, §1 | `Status` line removed; version and changelog lines added; §1 rewritten as this repository's reasons for v3 |
| 3.0 | 2026-09-11 | §2 | principle 2 amended (`MAP.md` links bucket indices); principles 9 (enforce or declare), 10 (in force only), 11 (documentation process here, system decisions in `docs/adr/`; a relocating record amends this standard) added; principles 3 and 4 name the tier registry, `WORKFLOW.md`, and `CONTRIBUTING.md` |
| 3.0 | 2026-09-11 | §3 | declared harness working directories in `docs/harness/external-harness-boundary.md` |
| 3.0 | 2026-09-11 | §4 | `contracts/README.md` named in the `contracts/` must item; `docs/ipc/` keeps must with the message-boundary criterion (message shape consumed outside the owning module); `WORKFLOW.md` and `CONTRIBUTING.md` listed as should; `docs/generated/` and `tests/e2e/` moved to may with conditions; `docs/tools/` and `docs/ci/` added as may; `docs/references/` removed (folded into `docs/knowledge/references/`); Accepted deviations added |
| 3.0 | 2026-09-11 | §5.1 | repo map defined as buckets with one line each; required-reading block; representative command table with its same-PR rule and §7.1 exemption |
| 3.0 | 2026-09-11 | §5.1A | workflow details routed to `WORKFLOW.md` or `CONTRIBUTING.md` instead of `AGENTS.md` |
| 3.0 | 2026-09-11 | §5.2 | bucket defined; bucket indices behind `MAP.md`; ten entries per bucket; no full listing; committed-index rule with the regenerate-and-diff pattern as the reading of "generated"; `contracts/README.md` excluded as a registry; Accepted deviations location; root-only filename |
| 3.0 | 2026-09-11 | §5.3 | transition state inside the document is not a lifecycle label |
| 3.0 | 2026-09-11 | §5.4 | decision clarification scoped to cross-module or long-lived consequence |
| 3.0 | 2026-09-11 | §5.5, §5.8, §5.9, §5.13 | enforcement markers added to the must-lists and rules; §5.5 rule line restates its list |
| 3.0 | 2026-09-11 | §5.6 | authority tiers and the `contracts/README.md` registry; mirror and reconciliation rules; the same-PR rule is mechanically enforced only for the artifacts the named checks read, the rest by review |
| 3.0 | 2026-09-11 | §5.7 | one living record per topic; slug identity; no status field; required sections; replacement, deletion, split, history-line, append-only, citation-form, and registry rules; relocating records amend this standard |
| 3.0 | 2026-09-11 | §5.10 | no lifecycle status line on guideline documents; bucket index named |
| 3.0 | 2026-09-11 | §5.11, §5.11A | declared harness directories listed; `references/` subfolder for copied material |
| 3.0 | 2026-09-11 | §5.12 | `docs/references/` section replaced by the Kiki-defined `docs/tools/` and `docs/ci/` buckets |
| 3.0 | 2026-09-11 | §6 | rows for `WORKFLOW.md`, `CONTRIBUTING.md`, `contracts/README.md`, `docs/knowledge/references/`, `docs/tools/`, `docs/ci/`; decision row rewritten; `docs/references/` row removed |
| 3.0 | 2026-09-11 | §7.1 | tier registry, decision records, `WORKFLOW.md`, and `CONTRIBUTING.md` added to the list; code is the fact; link enumerable code facts; checks are code: governance statements name the authority and do not copy its configuration |
| 3.0 | 2026-09-11 | §7.2 | tier registry, durable decisions, root commands, tool and CI docs, and decision records added to the same-PR list; rule changes are their own subject; record changes disclosed; rule changes update their verification |
| 3.0 | 2026-09-11 | §7.3 | the checklist document holds every item a `Reviewed:` marker cites |
| 3.0 | 2026-09-11 | §7.4 | "Mechanical validation (recommended)" replaced by six verification families with target checks (warn-first, failing after one release cycle); the family list is the coverage declaration and `CONTRIBUTING.md` declares who reviews |
| 3.0 | 2026-09-11 | §7.5, §7.6 | `MAP.md` entry cap; read-set budget of 20,000 words |
| 3.0 | 2026-09-11 | §7.7 | rule enforcement declaration and the four markers; a restatement that cites its owning marked rule needs no marker |
| 3.0 | 2026-09-11 | §8, §8.1 | writing rules 9 (language) and 10 (state layers); root-level names gain `WORKFLOW.md` and `CONTRIBUTING.md`; `MAP.md` root-only; numbered sequences narrowed; decision record slugs and rename procedure (a rename PR changes nothing else in the record); examples updated |
| 3.0 | 2026-09-11 | §9 | `adr-template.md` replaced by `decision-record-template.md` |
| 3.0 | 2026-09-11 | §10, §10.1 | migration pass and Kiki's migration state at adoption described; unenforced-rule sweep, coverage review, deviation review, obsolete-record deletion, quarterly pruning added |
| 3.0 | 2026-09-11 | §11, §11.1 | changelog-touch rule; release cycle defined; this changelog added |
| 3.0 | 2026-09-11 | §12 | summary shortened |

---

## 12) Summary

AFDS v3 treats the repository as a durable, navigable system of record. Every bucket has one index, every interface has one authoritative artifact, and every decision topic has one living record. Every binding rule names how it is verified, and the code is the fact when a document disagrees with it.
