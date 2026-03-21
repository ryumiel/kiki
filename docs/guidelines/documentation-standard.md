# Agent-Friendly Documentation Standard (AFDS v2)

**Status:** Proposed\
**Applies to:** Any code repository where AI agents and humans must reliably discover architecture, contracts, operating constraints, and verification paths.\
**Goal:** Make repository knowledge discoverable, durable, low-rot, and legible to both humans and agents.

---

## 1) Why AFDS v2 exists

AFDS v2 refines AFDS v1 around a few practical lessons:

- Root documents must stay small and navigational.
- Durable knowledge belongs in the repository, not scattered across chat threads or human memory.
- Documentation should be structured by responsibility, not convenience.
- Contracts, architecture boundaries, and quality rules must be mechanically enforceable where possible.
- Tricky material still needs to be documented, but it should live in the owning doc rather than in a generic side bucket.
- If execution plans are managed by an external harness, the repository should document the **boundary and assumptions**, not duplicate live plan state.

AFDS v2 is therefore a **repository legibility standard**, not a task-planning standard.

---

## 2) Core principles (non-negotiable)

1. **One canonical agent entry point:** `AGENTS.md` at repo root.
   - It is a short table of contents, not an encyclopedia.
2. **One canonical answer to “where is X?”:** `MAP.md` at repo root.
   - Optional generated indices are allowed only if derived from `MAP.md`.
3. **One source of truth per concern:**
   - Agent entry point → `AGENTS.md`
   - Navigation / file discovery → `MAP.md`
   - Interfaces / schemas → `contracts/`
   - System architecture → `docs/arch/`
   - Product / domain behavior → `docs/specs/`
   - Decisions / rationale → `docs/adr/`
   - Tech debt register → `docs/tech-debt/`
4. **Contract-first interfaces:** cross-module interfaces must be authoritative and machine-readable.
5. **Progressive disclosure:** agents should start from a small stable entry point, then load deeper docs only when needed.
6. **Docs close to change:** local/module-specific knowledge should live near the module when possible.
7. **Mechanical anti-rot:** wherever possible, correctness of docs and structure should be enforced by scripts, CI, or lint rules.
8. **Durable repo knowledge only:** the repository stores durable knowledge, not ephemeral run-state owned by an external harness.

---

## 3) What AFDS v2 explicitly does **not** do

AFDS v2 does **not** require in-repository task plans.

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

---

## 4) Required repository layout (baseline)

Your repository **must** have:

- `AGENTS.md` — canonical agent entry point
- `MAP.md` — canonical navigation index
- `docs/arch/` — system architecture and runtime topology
- `docs/ipc/` — protocol and integration narratives
- `contracts/` — authoritative machine-readable schemas/contracts

Your repository **should** have:

- `docs/specs/` — product/domain/feature specifications
- `docs/adr/` — architecture decision records
- `docs/guidelines/` — engineering, testing, logging, schema, and doc rules
- `docs/roadmap/` — roadmap direction, target outcomes, and sequencing
- `docs/tech-debt/` — known debt and cleanup backlog
- `docs/harness/` — external harness boundary, assumptions, and integration notes
- `docs/generated/` — generated references derived from source-of-truth artifacts
- `tests/e2e/` — end-to-end scenarios and verification scripts

Your repository **may** have:

- `docs/knowledge/` — repo-authored integration knowledge about external systems the repo does not own; use it for stable quirks, operating notes, and field-proven guidance that do not fit the canonical owned docs
- `docs/references/` — external/vendor reference material that is useful locally but is not repo-owned truth
- `README.md` — optional root landing page for first-visit context; helpful but not canonical for navigation or repo truth
- per-module breadcrumb docs — for major modules only
- `INDEX.json` or similar — only if generated from `MAP.md`

**Legacy note:** AFDS v2 does not define generic `docs/design/`, `docs/archive/`, or `/.context/` buckets. If a repo already has them, treat them as retiring migration leftovers: do not add new entries, and reclassify or delete contents until the buckets disappear.

---

## 5) Document responsibilities

### 5.1 `AGENTS.md` (root, canonical)

**Purpose:** Let an agent or new engineer orient within minutes.

**Must include:**

- one-paragraph repo overview
- golden path / end-to-end flow
- minimum run / test / debug commands
- top-level repo map
- links to `MAP.md` and the most-used docs

**Must not include:**

- exhaustive subsystem detail
- long troubleshooting sections
- deep implementation notes
- duplicated contract descriptions
- historical planning logs

**Rule:** `AGENTS.md` is a navigator, not a knowledge dump.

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

**Must not include:**

- canonical navigation rules that compete with `MAP.md`
- contributor workflow details that belong in `AGENTS.md`
- detailed architecture that belongs in `docs/arch/`
- authoritative behavior, contract, or policy definitions that belong elsewhere

**Rule:** Root `README.md` is optional. If it exists, it is a landing page, not a canonical navigation or source-of-truth document.

---

### 5.2 `MAP.md` (root, canonical index)

**Purpose:** Answer “Where do I find X?” reliably.

**Format requirement:** Map common questions to the single best file, folder, or test entry point.

**Rules:**

- If files move, `MAP.md` must be updated in the same PR.
- `MAP.md` is the canonical index.
- Any machine-readable index must be generated from `MAP.md`.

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

**Clarification:** Architecture docs may describe the current state, intended
direction, active transitions, and in-progress seams. They do not need to
pretend the system is fixed. Status belongs inside the document; folder choice
follows scope.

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

**Clarification:** If a document defines intended behavior, goals, constraints, or success criteria,
it belongs in `docs/specs/`. If it describes current system shape or module boundaries, it belongs
in `docs/arch/`. If it records a decision and its rationale, it belongs in `docs/adr/`.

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

**Rule:** Explain intent, sequencing, invariants, and examples. Contracts own field definitions.

---

### 5.6 `contracts/` (authoritative schemas)

**Purpose:** Single source of truth for interfaces.

**Rules:**

- Contracts must be machine-readable.
- Cross-module interfaces belong here.
- Contract changes require updating related docs/examples/tests in the same PR.
- Prose documents must link to contracts instead of duplicating them.

---

### 5.7 `docs/adr/` (decision records)

**Purpose:** Preserve durable “why” for important choices.

**Use for:**

- architecture decisions
- technology adoption/removal
- boundary changes
- schema evolution decisions
- major tradeoffs and rejected alternatives

**Do not use for:**

- temporary task notes
- brainstorming with no decision outcome
- active execution status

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

**Clarification:** Tech debt is a class of future problem or issue, not a roadmap item by default.
If resolving a debt item becomes a project-level target outcome, the roadmap may reference it, but
the debt record still belongs in `docs/tech-debt/` while the debt remains active.

**Recommended fields:**

- title
- affected module(s)
- impact
- why it exists
- cleanup trigger or suggested fix
- priority

**Rule:** Keep debt explicit and discoverable while it is active. When debt is resolved, delete
the debt record rather than keeping a resolved-debt archive in `docs/tech-debt/`. If the
resolution produced durable decisions, behavior changes, constraints, or maintenance guidance that
are not obvious from code alone, update the owning docs in the same change.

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

**Rule:** Move stable guidance here when `AGENTS.md` starts getting crowded.

---

### 5.11 `docs/harness/` (external harness boundary)

**Purpose:** Document how the repository relates to an external harness.

**Should include:**

- what the harness is expected to provide
- what the repository exposes or assumes
- boundary contracts and handoff artifacts
- reproducibility requirements
- limitations and non-goals

**Must not include:**

- live task state
- active progress notes
- ephemeral plan history

---

### 5.11A `docs/knowledge/` (external integration knowledge)

**Purpose:** Hold repo-authored knowledge about external systems the repo does
not own when that knowledge is useful but is not the canonical architecture,
spec, ADR, or contract truth.

**Use for:**

- stable operating notes about external systems or tools
- field-proven integration quirks, pitfalls, and debugging guidance
- Kiki-authored usage guidance for vendor or proprietary ecosystems when
  module docs would be overloaded

**Must not become:**

- a shadow architecture tree
- a shadow specs tree
- a dumping ground for uncategorized notes
- a generic appendix bucket for internal design work
- an archive of decision-shaping research once the important result has been
  merged into owned docs

**Rule:** Use `docs/knowledge/` only for Kiki-authored external integration
knowledge. Internal tricky logic belongs in module docs if one module owns it,
in `docs/arch/` if it crosses module boundaries, and in `docs/harness/` when
it is really a harness or environment assumption. Stale or superseded
investigations should be merged upward and the standalone note deleted once its
durable result lives in owned docs.

---

### 5.12 `docs/references/` (optional external/vendor references)

**Purpose:** Keep upstream or vendor reference material in one clearly non-canonical place.

**Use for:**

- external API references copied into the repo for convenience
- vendor integration notes or protocol references that are not owned by the repo
- upstream documentation snapshots kept to support local development

**Rules:**

- This bucket is optional and never canonical for repo behavior.
- Keep repo-authored analysis, architecture implications, and operating guidance in owned docs. Only Kiki-authored knowledge about external systems belongs in `docs/knowledge/` or module docs rather than here.
- Do not let this bucket become a shadow architecture or shadow specs tree.
- Prefer small, clearly labeled references over dumping unrelated vendor docs.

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
- Put tricky algorithms, non-obvious invariants, and implementation constraints
  here when one module clearly owns them.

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

- “What is this project at a glance?” → `README.md` if present
- “What is this repo and how do I start?” → `AGENTS.md`
- “Where do I find X?” → `MAP.md`
- “What is the system shape?” → `docs/arch/`
- “What behavior should the product have?” → `docs/specs/`
- “What is the contract between systems?” → `contracts/`
- “How do these systems talk?” → `docs/ipc/`
- “Why did we choose this design?” → `docs/adr/`
- “What major work remains over time?” → `docs/roadmap/`
- “Where is the current or in-progress cross-module architecture for <area>?” → `docs/arch/`
- “Where does module-owned subsystem architecture belong?” → module docs
- “Where is the supporting investigation, appendix, or field analysis for <area>?” → merge its durable result into the canonical owned doc; use module docs for module-owned internals, `docs/knowledge/` for external systems we do not own, and `docs/harness/` for harness or environment assumptions
- “What structural debt is known?” → `docs/tech-debt/`
- “What are the team/repo rules?” → `docs/guidelines/`
- “How does the external harness relate to this repo?” → `docs/harness/`
- “Where is upstream/vendor reference material that is not repo-owned truth?” → `docs/references/` (if present)
- “Where does Kiki-authored integration knowledge about an external system belong?” → `docs/knowledge/` or module docs, not `docs/references/`
- “How does this module work locally?” → module docs
- “Why is this one tricky thing the way it is?” → module docs if one module owns it, `docs/arch/` if it is cross-module, `docs/knowledge/` if it is an external-system quirk, or `docs/harness/` if it is really a harness/environment constraint

---

## 7) Governance to prevent doc rot

### 7.1 No duplicate sources of truth

If something is authoritative, it must live in exactly one place.

At minimum:

- agent entry point → `AGENTS.md`
- navigation index → `MAP.md`
- interfaces → `contracts/`
- architecture decisions → `docs/adr/`
- current system architecture overview → `docs/arch/`

### 7.2 Same-PR update rules

A PR must update docs when it changes:

- interfaces/contracts
- major file paths or directory layout
- module boundaries
- externally visible behavior
- run/test/debug procedures
- tricky logic requiring new local context

### 7.3 Review checklists

Use [documentation-checklists.md](documentation-checklists.md) for the quick
review checklist and gardening checklist. AFDS defines the policy; the
checklist doc is the fast operational lookup.

### 7.4 Mechanical validation (recommended)

Repositories adopting AFDS v2 should add automated checks where practical:

- broken link checks
- markdown linting
- path validation for referenced files
- schema/doc cross-reference validation
- generated index freshness checks
- structure linting (required files/folders present)
- architecture boundary validation where possible

### 7.5 Soft size and scan limits (recommended)

- `AGENTS.md`: scannable in under 2 minutes; roughly 400–900 words; 5–8 top-level sections
- `MAP.md`: compact but useful
- module `README.md`: short, operational, local
- module `architecture.md`: focused on ownership, data flow, tricky constraints, and failure modes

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

---

### 8.1 File naming conventions

AFDS v2 recommends predictable, low-ambiguity naming for documentation files.

#### Root-level canonical docs

Use fixed conventional names for globally important root entry documents when they exist:

- `AGENTS.md`
- `MAP.md`
- `README.md`

`AGENTS.md` and `MAP.md` are canonical root entry documents. `README.md` is optional and, if present, serves as a landing page rather than a canonical source of truth.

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

Do not use names like:

- `final.md`
- `new-plan.md`
- `notes-v2.md`
- `misc.md`
- `temp.md`

Prefer names that describe enduring responsibility or topic.

#### Reserved conventional names

Use these conventional names consistently when they match intent:

- `README.md` — local entrypoint for a folder or module
- `architecture.md` — local design and internal structure for a module
- `overview.md` — high-level entry doc for a doc area
- `index.md` — only if the repo deliberately uses index-style docs in that subtree

#### Numbered sequences

Use numeric prefixes only when ordering matters and should remain stable.

Good uses:

- ADRs: `adr-0001-short-title.md`, `adr-0002-another-decision.md`
- roadmap phases: `01-foundation.md`, `02-integration.md`

Do not use numeric prefixes when files are just topic buckets with no meaningful sequence.

#### Dates in filenames

Avoid dates in filenames for active canonical docs unless time is part of the document’s identity.

Good uses:

- archives
- release notes
- incident reports
- meeting records if your repo intentionally stores them

Do not use dates for enduring architecture/spec/guideline documents that should remain stable over time.

#### Version markers in filenames

Avoid `v2`, `v3`, `final`, or similar filename suffixes for active canonical docs.

Use Git history, ADRs, or explicit version fields inside the document instead.

#### Directory-level consistency

Within a given directory, use one naming style consistently.

For example:

- `docs/specs/feature-a.md`, `docs/specs/feature-b.md`
- `docs/arch/overview.md`, `docs/arch/runtime-topology.md`
- `docs/adr/adr-0001-contract-first-interfaces.md`
- `crates/example-module/architecture.md`

**Rule:** Prefer names that help a reader predict the file’s purpose before opening it.

---

## 9) Reference Docs

Use standalone reference documents instead of copying template blocks out of
AFDS itself.

- ADR template: [adr-template.md](adr-template.md)
- Module doc template: [module-doc-template.md](module-doc-template.md)
- Roadmap item template: [roadmap-item-template.md](roadmap-item-template.md)
- Tech debt template: [tech-debt-template.md](tech-debt-template.md)
- Review and gardening checklists: [documentation-checklists.md](documentation-checklists.md)

---

## 10) Gardening policy for existing repos

Repositories adopting AFDS v2 from an already-populated codebase may require a dedicated **initial gardening pass**.

That initial migration work should be documented separately from AFDS itself.

AFDS v2 defines the **target steady-state standard** and the **ongoing gardening expectations** after adoption, not the full migration playbook.

### 10.1 Ongoing gardening policy

After adoption, documentation should be maintained through continuous small maintenance in normal feature and refactor PRs.

Recommended ongoing gardening activities:

- keep `AGENTS.md` small and navigational
- update `MAP.md` whenever files or directories move
- add ADRs when durable decisions are made
- update `docs/tech-debt/` when structural debt is discovered, reprioritized, or removed after resolution
- add module docs only when a module becomes complex enough to justify them
- capture tricky behavior in module docs, `docs/arch/`, `docs/knowledge/`, or `docs/harness/` based on ownership
- reclassify or delete files that still live in repo-local retirement buckets until those buckets disappear
- remove or merge stale docs that no longer have clear ownership
- keep examples, contracts, and tests aligned in the same PR
- periodically run and fix doc validation checks

**Rule:** After adoption, gardening should happen incrementally in normal feature and refactor PRs rather than through repeated large cleanup projects.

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

---

## 12) Summary

AFDS v2 treats the repository as a durable, navigable system of record.

It keeps root docs small, moves durable knowledge into structured locations, keeps contracts authoritative, uses `docs/arch/` for current cross-module architecture, uses module docs for owned subsystem architecture, reserves `docs/knowledge/` for Kiki-authored external integration knowledge, keeps generic side buckets out of the normative documentation model, and explicitly separates repository knowledge from external harness execution state.
