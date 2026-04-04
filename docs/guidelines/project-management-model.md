# Project Management Model

**Status:** Draft  
**Applies to:** Kiki repository planning, delivery, and artifact ownership  
**Goal:** Keep project direction, problem tracking, shipped changes, and temporary execution state clearly separated so humans and agents can collaborate without duplicating or blurring responsibility.

---

## 1) Why this document exists

Kiki needs a small, explicit planning model that is conceptually clear before it is mapped onto any specific tool such as GitHub.

This document defines:

- the vocabulary we use for project management artifacts
- which system is authoritative for each artifact
- what belongs in the repository, in the external issue tracker, in the PR system, or only in the active agent session
- how this model relates to the documentation standard

This document is about **project management and artifact handling**. It does not replace
[documentation-standard.md](documentation-standard.md), which defines where durable repository
knowledge belongs.

---

## 2) Core principles

1. **Repository owns durable truth.**
   - Long-lived goals, intended behavior, architecture, contracts, and decisions belong in repo docs and code.
2. **The external issue tracker owns live work tracking.**
   - Active issue decomposition, assignment, status, and issue linkage belong in the issue tracker.
3. **The PR system owns review and merge flow for shipped changes.**
   - Pull-request review, merge state, and branch-to-change linkage belong in the PR system.
4. **Agent sessions own temporary execution detail.**
   - Step-by-step plans for completing one issue or PR stay local to the active session unless their durable result belongs elsewhere.
5. **Do not create duplicate planning systems.**
   - A project artifact should have one clear system of record.
6. **Use outcome language for repo-level planning.**
   - Repository planning artifacts should describe target outcomes and boundaries, not step-by-step implementation plans.
7. **Keep concepts tool-neutral.**
   - The planning model should describe what the artifact means first, then map that meaning onto GitHub or another tool operationally.

---

## 3) Planning vocabulary

### 3.1 Spec

**Meaning:** A durable statement of intended behavior, goals, constraints, non-goals, and success criteria.

**Purpose:** Define what Kiki should achieve or how an area should behave.

**System of record:** Repository docs.

**Typical location:** `docs/specs/`

**Related owned docs:**

- `docs/arch/` describes the current system shape that supports the spec
- `docs/adr/` records important decisions and rationale related to the spec

**Boundary rule:** If the document defines intended behavior or success criteria, it is a spec.
If it describes current system structure or module boundaries, it is architecture.
If it records a decision and its rationale, it is an ADR.

### 3.2 Roadmap

**Meaning:** The ordered set of major target outcomes Kiki is pursuing over time.

**Purpose:** Show project-level direction and sequencing.

**System of record:** Repository docs.

**Typical location:** `docs/roadmap/`

### 3.3 Roadmap item

**Meaning:** One meaningful multi-PR target outcome on the roadmap.

**Purpose:** Describe a project outcome that requires coordinated work across multiple issues or PRs.

**System of record:** Repository docs.

**Typical location:** `docs/roadmap/`

**Examples:**

- First-run readiness
- Flight-context intent safety
- Provider-backed realtime voice path

### 3.4 Issue

**Meaning:** One concrete problem or task to solve.

**Purpose:** Represent a unit of executable work.

**System of record:** The external issue tracker, currently GitHub Issues.

**Important distinction:** An issue is the problem statement, not the patch.

**Clarification:** Tech debt is a kind of future issue or problem to solve. It is not a roadmap item by default.
Kiki records active structural debt in `docs/tech-debt/`. When a debt item is resolved, delete
the debt record. If the resolution leaves behind durable decisions, behavior changes,
constraints, or maintenance guidance that are not obvious from code alone, capture that in the
owning docs in the same change. A roadmap item may reference that debt only when resolving it
becomes a project-level target outcome.

**Promotion to the issue tracker.** When a tech-debt item is Medium or higher priority and has
an actionable cleanup trigger, create a corresponding GitHub issue with the `tech-debt` label.
The issue body should summarize the problem and link to the debt doc. The debt doc remains the
knowledge surface (why, context, cleanup direction); the issue is the planning surface (when to
schedule). Low-priority items without an imminent trigger stay in `docs/tech-debt/` only.

### 3.5 Pull Request (PR)

**Meaning:** The proposed repository change that lands code, documentation, tests, or contracts.

**Purpose:** Ship a concrete solution to one or more issues.

**System of record:** The PR system, currently GitHub Pull Requests.

**Important distinction:** A PR is the shipped change, not the problem definition.

### 3.6 Agent-local plan

**Meaning:** Temporary execution detail for completing the current issue or PR.

**Purpose:** Help the active agent or operator carry out the work.

**System of record:** The active session or local planning context.

**Rule:** Agent-local plans are not durable repo artifacts by default.

---

## 4) Ownership and system of record

| Artifact | Purpose | Owner | System of record |
|---|---|---|---|
| `Spec` | Define durable intended behavior, goals, constraints, and success criteria | Repository and document owners | Repository docs |
| `Roadmap` | Define project-level direction and sequencing | Project maintainers and repository | Repository docs |
| `Roadmap item` | Define one major multi-PR target outcome | Project maintainers and repository | Repository docs |
| `Issue` | Represent one concrete problem or task to solve | Assigned person or agent | External issue tracker, currently GitHub Issues |
| `PR` | Propose and merge the actual change | PR author until merge | PR system, currently GitHub Pull Requests |
| `Agent-local plan` | Hold temporary execution detail for the current issue or PR | Active agent or operator | Session or local context |

---

## 5) Repo vs issue tracker vs PR system vs agent-local

### 5.1 Repository

The repository should store:

- durable specs
- the roadmap and roadmap items
- architecture, ADRs, contracts, and owned operating guidance
- code and tests

The repository should not store:

- live issue status
- detailed step-by-step single-PR execution plans
- temporary task decomposition already tracked in the issue tracker

### 5.2 External issue tracker

The external issue tracker should store:

- issues and any optional grouping structures the team chooses to use
- assignments, labels, and issue linkage
- live issue status

The external issue tracker should not be treated as the durable source of truth for:

- architecture
- product behavior specifications
- contracts
- repository operating rules

### 5.3 PR system

The PR system should store:

- PR review and merge flow
- merge status for shipped changes
- issue-to-change linkage where supported

The PR system should not be treated as the durable source of truth for:

- product behavior specifications
- architecture
- repository operating rules

### 5.4 Agent-local context

Agent-local context should store:

- temporary implementation plans
- active sequencing for the current task
- scratch reasoning that does not need to become durable repository knowledge

When the work creates durable truth, that result must be written back into the repository in the
appropriate owning artifact.

---

## 6) Relationship between artifacts

Use the following hierarchy:

- `Spec` defines what success looks like.
- `Roadmap` organizes major target outcomes over time.
- `Roadmap item` defines one major target outcome toward that success.
- `Issue` defines a concrete unit of work.
- `PR` lands the work.
- `Agent-local plan` is how the current issue or PR gets executed.

This means:

- roadmap items are outcome groupings
- issues are execution units
- PRs are merge vehicles

---

## 7) Roadmap model

Kiki uses `docs/roadmap/` for project-level direction.

In this model:

- the **roadmap** is the ordered set of active, planned, and future roadmap items
- a **roadmap item** is one target outcome with clear problem statement and exit criteria

### 7.1 Roadmap item criteria

Something should be tracked as a roadmap item only when it:

- spans multiple PRs
- represents a meaningful target outcome rather than one implementation task
- affects project sequencing, delivery, or shared direction

If a body of work does not meet those criteria, it should usually stay in the external issue tracker as one or more issues.
This includes most tech-debt items unless their resolution becomes a project-level target outcome.

### 7.2 Roadmap item content

A roadmap item doc may include:

- status
- problem statement
- desired outcome
- why it matters now
- dependencies
- exit criteria
- links to owning specs, architecture, ADRs, contracts, or tech debt

A roadmap item doc must not become:

- a live issue tracker
- a single-PR implementation plan
- a storage area for detailed technical sketches that belong in owning docs

---

## 8) Issue tracker and PR system model

Kiki currently uses GitHub for live work management, but the concepts in this document are not defined by GitHub's object model.

### 8.1 Issue model

An issue is the normal unit of executable work.

An issue should:

- describe one concrete problem or task
- be small enough to reason about as one unit of execution
- link to the relevant roadmap item or spec when helpful

Recommended convention:

- one issue should usually map to one PR

This is a workflow convention, not a hard definition. The goal is clarity, not forced bookkeeping.

**Issue content guidance.** An issue body should include: a problem statement (what is wrong or
missing), acceptance criteria (observable conditions that mean "done"), and affected modules
(which crates or directories are involved). When an issue has a hard code dependency on another,
set a `blocked by` relationship in GitHub rather than noting it only in prose.

### 8.2 PR model

A PR should:

- propose the concrete repository change
- reference the issue or issues it addresses
- carry the code, docs, tests, and contract updates needed to make the change mergeable

### 8.3 Tool-specific grouping

GitHub supports tool-specific grouping objects such as parent issues, sub-issues, labels, and Milestones.

Kiki may use those operationally, but they are not first-class planning concepts in this model.
They are tracker features, not part of the core vocabulary.

**Current operational conventions.** The `tech-debt` label identifies debt items promoted from
`docs/tech-debt/` to the issue tracker for planning visibility (see section 3.4 for promotion
criteria). Issue dependency relationships
encode hard code dependencies within a milestone — soft sequencing preferences stay in the
roadmap doc, not in the tracker. Milestones map to the delivery sequencing defined in
`docs/roadmap/README.md`; do not create milestones beyond what can be concretely planned. When a milestone closes,
update the roadmap README's delivery sequencing narrative in the same PR (adjust the prose
to reflect completed work as the new baseline and advance the remaining sequencing) — do
not add a parallel status field for milestones, since milestone completion status lives in
the issue tracker (see section 9).

### 8.4 Branch naming convention

Use `<type>/<scope>-<short-description>` (e.g., `fix/rio-reconnect-backoff`,
`feat/gauge-cli`). The type and scope follow the same Conventional Commits
vocabulary used for commit messages and PR titles.

---

## 9) Status ownership

Status should be owned by the system where the artifact lives.

- roadmap item status lives in `docs/roadmap/`
- issue status lives in the external issue tracker
- PR status lives in the PR system
- agent-local plan state lives in the active session

Do not duplicate live status across repository docs, the external issue tracker, and the PR system unless there is a clear reason and one side remains explicitly authoritative.

---

## 10) Artifact lifecycle rules

### 10.1 When to create or update a spec

Create or update a spec when:

- intended behavior changes
- goals or non-goals become clearer
- success criteria need to become explicit

### 10.2 When to create or update a roadmap item

Create or update a roadmap item when:

- a major multi-PR target outcome becomes important enough to affect project sequencing
- existing roadmap item status, dependencies, or exit criteria materially change

### 10.3 When to create an issue

Create an issue when:

- there is one concrete problem or task to solve
- the work can be discussed, assigned, and reviewed as one execution unit

### 10.4 When to update repository docs after implementation

When work lands, update the durable owning docs in the same PR when it changes:

- contracts or interfaces
- product behavior
- architecture or module boundaries
- run, test, or debug procedures
- important design decisions

---

## 11) Non-goals

This model does not:

- require a separate external issue tracker
- require in-repository single-PR plan documents
- replace the documentation standard
- define release management policy
- require a tool-specific grouping object to exist for every body of work

---

## 12) Alignment with the documentation standard

This document complements [documentation-standard.md](documentation-standard.md).

The documentation standard answers:

- where durable repository knowledge belongs
- how documentation buckets are owned
- how to keep docs legible and low-rot

This project management model answers:

- what planning artifacts exist
- who owns each artifact
- which system is authoritative for each artifact
- what belongs in repo docs versus the external issue tracker versus the PR system versus agent-local context

In short:

- `documentation-standard.md` defines repository knowledge structure
- `project-management-model.md` defines planning vocabulary and artifact ownership
