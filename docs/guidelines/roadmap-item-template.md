# Roadmap Item Template

Use this template when a body of work spans multiple PRs, represents a
meaningful target outcome, and affects project sequencing. If it does not meet
those criteria, track it as one or more issues in the external issue tracker
instead.

## Naming

- Use lowercase `kebab-case` filenames in `docs/roadmap/`.
- Keep names short and outcome-oriented.
- Prefer one file per roadmap item.

## Template

```md
# <Title> Roadmap

> **Status:** Planned | Active | Active follow-through | Complete
> **Owner area:** `<module or directory>` (or **Affected areas:** when cross-cutting)

## Goal

<What this roadmap item should achieve — one or two sentences>

## Why This Is A Roadmap Item

<Why this work matters now and why it spans multiple PRs rather than living as
a single issue>

## Remaining Work / Workstreams

<Problem statement, open design space, and exit criteria for each open
workstream. Use "Remaining Work" for sequential phases or follow-through;
use "Workstreams" for parallel workstreams. Pick one heading per item.>

## Dependencies

<Links to owning specs, architecture, ADRs, contracts, IPC docs, or tech debt
that this roadmap item depends on or must update>

## Exit Criteria

<Concrete conditions that must be true for this roadmap item to close>

## Non-Goals

<What this roadmap item explicitly does not cover>

## Closeout Rule

<Where durable results should move when this roadmap item completes, and
whether this file should be reduced to follow-up work or deleted entirely>
```

## Usage Notes

- Keep roadmap items focused on problem statement, target outcome,
  dependencies, and exit criteria.
- Do not let a roadmap item become a live task tracker, single-PR
  implementation plan, or storage area for detailed technical sketches.
- Use "Owner area" when a single module or directory clearly owns the work.
  Use "Affected areas" to list all involved modules for cross-cutting items.
- When a roadmap item completes, move durable results into owning docs
  (`docs/arch/`, `docs/ipc/`, `docs/specs/`, `docs/adr/`, `docs/tech-debt/`,
  or module docs), then delete the stale roadmap artifact.
- See [project-management-model.md](project-management-model.md) sections 7.1
  and 7.2 for the full roadmap item criteria and content rules.
