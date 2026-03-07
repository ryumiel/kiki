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
- Deep context is useful, but only when narrowly scoped.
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
- `docs/roadmap/` — milestone-level direction and sequencing
- `docs/tech-debt/` — known debt and cleanup backlog
- `docs/harness/` — external harness boundary, assumptions, and integration notes
- `docs/generated/` — generated references derived from source-of-truth artifacts
- `tests/e2e/` — end-to-end scenarios and verification scripts

Your repository **may** have:

- `docs/knowledge/` — repo-authored integration knowledge about external systems the repo does not own; use it for stable quirks, operating notes, and field-proven guidance that do not fit the canonical owned docs
- `docs/design/` — legacy transitional bucket only if the repo already has one; it is not part of the target steady-state model and new docs should not land here by default
- `docs/references/` — external/vendor reference material that is useful locally but is not repo-owned truth
- `README.md` — optional root landing page for first-visit context; helpful but not canonical for navigation or repo truth
- `/.context/` — tightly scoped deep dives for tricky logic
- per-module breadcrumb docs — for major modules only
- `INDEX.json` or similar — only if generated from `MAP.md`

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

**Purpose:** Describe milestone-level direction and sequencing.

**May include:**

- phases
- capability milestones
- dependencies between milestones
- exit criteria for major stages

**Must not become:**

- a live task tracker
- a duplicate of external harness plans

---

### 5.8A `docs/design/` (legacy transitional bucket)

**Purpose:** Describe how to handle repositories that already contain a
`docs/design/` bucket.

**Use only for:**

- legacy documents pending reclassification during incremental gardening
- temporary staging during an explicitly bounded cleanup pass when immediate reclassification is impractical

**Must not become:**

- a dumping ground for unrelated notes
- a live task tracker
- the default home for new docs
- a permanent architecture or proposal bucket
- a duplicate of `docs/arch/`, `docs/specs/`, `docs/adr/`, or `docs/roadmap/`
- a substitute for module-local docs when the material is tightly owned by one module

**Rule:** AFDS v2 does not require `docs/design/` in the target steady state.
Put docs where their scope belongs, and keep status inside the document.

- current chosen system-level or cross-module architecture → `docs/arch/`
- current module-owned subsystem architecture → module-local `architecture.md` or `README.md`
- intended product or domain behavior → `docs/specs/`
- accepted durable decision and rationale → `docs/adr/`
- durable supporting evidence that must travel with the chosen design → merge into `docs/arch/`, `docs/adr/`, or module docs
- narrow tricky internal topics → `/.context/`
- repo-authored integration knowledge about external systems the repo does not own → `docs/knowledge/` or module docs
- milestone-level direction and sequencing → `docs/roadmap/`
- completed, superseded, or deprecated work with historical value → `docs/archive/`

**Steady state:** If `docs/design/` exists in a repo adopting AFDS v2, it
should shrink toward zero and be removed rather than become a long-term bucket.

---

### 5.9 `docs/tech-debt/` (debt register)

**Purpose:** Track known structural debt that should survive beyond any one run or PR.

**Recommended fields:**

- title
- affected module(s)
- impact
- why it exists
- cleanup trigger or suggested fix
- status or priority

**Rule:** Keep debt explicit and discoverable.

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
knowledge. Narrow internal tricky topics belong in `/.context/`; durable
architecture, rationale, and spec content belong in owned docs; stale or
superseded investigations should be merged upward, archived, or removed.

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

**Use when:**

A module has enough complexity that a reader cannot answer the following from code alone:

- What does this module own?
- Where are its entry points?
- What are its boundaries?
- How do I test it?
- What non-obvious constraints matter?

---

### 5.14 `/.context/` (optional deep dives)

**Purpose:** Pull-on-demand explanation for hard, narrow topics.

**Use for:**

- subtle algorithms
- unusual invariants
- tricky edge cases
- integration quirks
- “why this ugly thing must exist” explanations

**Rules:**

- One topic per file.
- Keep files small and sharply scoped.
- Link from `MAP.md`, module docs, or relevant architecture docs.
- Do not use as a dumping ground.
- Do not duplicate authoritative docs.

**Do not use for:**

- general architecture overviews
- random scratch notes
- roadmap tracking
- plan/progress logs
- broad product documentation

**Decision test:**

Create a `.context` file only if code + normal docs are still insufficient for a competent engineer/agent to understand a narrow tricky topic correctly.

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
- “Where is the supporting investigation, appendix, or field analysis for <area>?” → the canonical owned doc, module docs, `/.context/`, or `docs/archive/` depending on scope and ongoing value
- “What structural debt is known?” → `docs/tech-debt/`
- “What are the team/repo rules?” → `docs/guidelines/`
- “How does the external harness relate to this repo?” → `docs/harness/`
- “Where is upstream/vendor reference material that is not repo-owned truth?” → `docs/references/` (if present)
- “Where does Kiki-authored integration knowledge about an external system belong?” → `docs/knowledge/` or module docs, not `docs/references/`
- “How does this module work locally?” → module docs
- “Why is this one tricky thing the way it is?” → `/.context/`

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

### 7.3 PR checklist (required)

Every PR should answer:

- **Interface changed?**
  - update `contracts/`
  - update related `docs/ipc/` examples/explanations
  - update affected tests/e2e scenarios
- **Docs/code moved or new major path added?**
  - update `MAP.md`
- **Root workflow changed?**
  - update `AGENTS.md`
- **Major module added or reshaped?**
  - add/update module breadcrumb docs
- **New durable design decision made?**
  - add/update an ADR
- **New architecture or analysis doc added?**
  - confirm it is stored by scope: `docs/arch/` for repo-level architecture, module docs for owned subsystem architecture, `docs/specs/` for intended behavior, `docs/knowledge/` only for Kiki-authored external integration knowledge, `/.context/` for narrow tricky internal topics, `docs/roadmap/` for milestone planning, and `docs/archive/` for historical material
- **Legacy `docs/design/` doc touched?**
  - confirm whether it can be reclassified now instead of keeping it in the transitional bucket
- **New structural debt discovered?**
  - update `docs/tech-debt/`
- **New tricky logic introduced?**
  - add a focused `.context` note and link it
- **Harness boundary changed?**
  - update `docs/harness/`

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
- `.context/*`: one topic, small and focused
- module `README.md`: short, operational, local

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

For most documentation files under `docs/`, modules, and `/.context/`:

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
- `.context/recipient-resolution.md`

**Rule:** Prefer names that help a reader predict the file’s purpose before opening it.

---

## 9) Templates

### 9.1 `AGENTS.md`

```md
# AGENTS

## What this repo is
<One paragraph>

## Golden Path
1. <Step> → <doc/code>
2. <Step> → <doc/code>
3. <Step> → <doc/code>

## How to run
- Prereqs:
- Setup:
- Run:
- Common env vars:

## How to test
- Unit:
- Integration:
- E2E:

## Where to find things
- /docs/arch/ — system architecture
- /docs/ipc/ — protocols and examples
- /docs/specs/ — product/domain specs
- /contracts/ — authoritative schemas
- /docs/guidelines/ — repo rules
- /docs/harness/ — external harness boundary
- /.context/ — tricky deep dives (if present)

## Index
- MAP.md
- <top doc 1>
- <top doc 2>
```

### 9.2 `MAP.md`

```md
# MAP

## Common questions → best file
- How do I run the project locally? → AGENTS.md
- What is the overall architecture? → docs/arch/overview.md
- Where are the interface contracts? → contracts/
- How do systems A and B communicate? → docs/ipc/<name>.md
- Where is the <feature> spec? → docs/specs/<feature>.md
- Why was <decision> made? → docs/adr/adr-<id>-<title>.md
- What tech debt is known here? → docs/tech-debt/
- How does the external harness integrate? → docs/harness/
- Where is the tricky logic for <topic>? → .context/<topic>.md
```

### 9.3 ADR template

```md
# ADR-<id>: <Title>

## Status
Proposed | Accepted | Superseded

## Context
<Problem and constraints>

## Decision
<What was decided>

## Consequences
<Tradeoffs, follow-on effects>

## Alternatives considered
- <Option A>
- <Option B>
```

### 9.4 Module docs mini-template

``

```md
# <Module>

## Purpose
## Public API / entry points
## Dependencies
## Quickstart
```

``

```md
# <Module> Architecture

## Ownership
## Data flow
## Key decisions
## Non-obvious constraints
## Failure modes & observability
```

### 9.5 `.context/<topic>.md`

```md
# <Topic>

## Why this exists
## The tricky rule
## Invariants / edge cases
## Failure modes
## Related files
```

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
- update `docs/tech-debt/` when structural debt is discovered or resolved
- add module docs only when a module becomes complex enough to justify them
- add `.context` notes only for narrow tricky topics
- shrink and remove any legacy `docs/design/` bucket over time by reclassifying docs by scope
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

It keeps root docs small, moves durable knowledge into structured locations, keeps contracts authoritative, uses `docs/arch/` for current cross-module architecture, uses module docs for owned subsystem architecture, reserves `docs/knowledge/` for Kiki-authored external integration knowledge, treats any `docs/design/` bucket as transitional rather than normative, keeps `.context` rare and sharp, and explicitly separates repository knowledge from external harness execution state.

