# Roadmap Docs Drifting Into Issue Tracking

## Status

Accepted debt

## Affected Modules

- `docs/roadmap/`
- `docs/guidelines/project-management-model.md`
- `docs/guidelines/documentation-standard.md`

## Impact

Roadmap docs are intended to stay outcome-focused, but they can drift into task-level progress,
checklists, or issue-tracker detail over time. When that happens, the roadmap starts competing
with the external issue tracker instead of summarizing target outcomes and sequencing.

## Why It Exists

Kiki now has explicit rules for roadmap items versus issues, but those rules rely on ongoing
author discipline during feature work and documentation updates. There is not yet a mechanical
check or review heuristic that reliably catches roadmap docs turning into live task tracking.

## Suggested Cleanup Direction

- Add a review heuristic or lightweight lint rule that flags task-tracker language in `docs/roadmap/`.
- Keep roadmap item docs focused on problem statement, target outcome, dependencies, and exit criteria.
- Move task-level progress and implementation decomposition back to the external issue tracker when found.
- Update [docs/guidelines/documentation-checklists.md](../guidelines/documentation-checklists.md) if a stronger review rule is adopted.

## Cleanup Trigger

This debt should be addressed when roadmap docs start accumulating task lists, issue-by-issue
status updates, or repeated confusion about whether progress belongs in `docs/roadmap/` or the
external issue tracker.

## Priority

Medium

## Related Docs

- [docs/roadmap/README.md](../roadmap/README.md)
- [docs/guidelines/project-management-model.md](../guidelines/project-management-model.md)
- [docs/guidelines/documentation-standard.md](../guidelines/documentation-standard.md)
- [docs/guidelines/documentation-checklists.md](../guidelines/documentation-checklists.md)
