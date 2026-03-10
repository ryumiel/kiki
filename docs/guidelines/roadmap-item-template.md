# Roadmap Item Template

Use this template when a body of work spans multiple PRs, represents a
meaningful target outcome, and affects project sequencing. If it does not meet
those criteria, track it as one or more issues in the external issue tracker
instead.

The preferred shape for Kiki roadmap items is **capability-oriented**:

- what pilot-visible capability this work should unlock or improve
- which technical enablers must exist underneath
- which risks or unknowns still affect delivery
- what must be true before the roadmap item is genuinely done

## Naming

- Use lowercase `kebab-case` filenames in `docs/roadmap/`.
- Keep names short and outcome-oriented.
- Prefer one file per roadmap item.
- Prefer stable capability or outcome names over temporary phase labels.

## Template

```md
# <Title> Roadmap

> **Status:** Exploratory | Planned | Active | Active follow-through | Complete
> **Owner area:** `<module or directory>` (or **Affected areas:** when cross-cutting)

## Goal

<What durable capability or target outcome this roadmap item should achieve —
one or two sentences>

## Why This Is A Roadmap Item

<Why this matters now, why it affects sequencing, and why it spans multiple
PRs rather than living as a single issue>

## Current Status

<What is already true today, what gap still remains, and why this is not yet
complete>

## Pilot-Visible Outcomes

<What pilots or operators should be able to do, observe, or rely on when this
roadmap item succeeds>

## Technical Enablers

<The major architectural, runtime, contract, integration, or UX capabilities
that must exist underneath. Keep this outcome-level, not task-level.>

## Key Risks / Unknowns

<The main delivery risks, open questions, or validation gaps that still affect
scope, feasibility, or sequencing>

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

- Keep roadmap items focused on capability outcomes, problem framing,
  dependencies, risks, and exit criteria.
- Anchor the item in pilot-visible value when possible, even for architecture-
  heavy work.
- Use "Technical Enablers" for the major system capabilities that must exist;
  do not turn that section into a step-by-step implementation plan.
- Use "Current Status" to explain what remains without drifting into issue-by-
  issue live status tracking.
- If phases or sub-stages help explain sequencing, keep them subordinate to the
  roadmap item rather than making the document a phase log.
- Do not let a roadmap item become a live task tracker, single-PR
  implementation plan, or storage area for detailed technical sketches.
- Use "Owner area" when a single module or directory clearly owns the work.
  Use "Affected areas" to list all involved modules for cross-cutting items.
- When a roadmap item completes, move durable results into owning docs
  (`docs/arch/`, `docs/ipc/`, `docs/specs/`, `docs/adr/`, `docs/tech-debt/`,
  or module docs), then delete the stale roadmap artifact.
- See [project-management-model.md](project-management-model.md) sections 7.1
  and 7.2 for the full roadmap item criteria and content rules.
