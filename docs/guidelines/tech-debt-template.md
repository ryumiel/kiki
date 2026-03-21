# Tech Debt Template

Use this template for active structural limitations or accepted gaps that
should survive beyond the current PR or session. If the debt is small enough to
fix immediately, fix it instead of documenting it.

## When To Add A Tech Debt Item

- The limitation is structural, not a one-line bug.
- Fixing it now is not practical or not worth the cost.
- Future contributors need to know it exists.
- There is a clear cleanup trigger or condition under which it should be
  addressed.

## Naming

- Use lowercase `kebab-case` filenames in `docs/tech-debt/`.
- Keep names short and descriptive of the debt, not the fix.
- Prefer one file per debt item when explanation needs more than a sentence.

## Template

```md
# <Title>

## Affected Modules

- `<module or directory>`

## Impact

<What this debt costs — user-facing limitations, developer friction,
correctness risks, or blocked workflows>

## Why It Exists

<Why this gap was accepted — original design constraints, prioritization
tradeoffs, or missing prerequisites>

## Suggested Cleanup Direction

<Concrete steps or design direction for resolving this debt>

## Cleanup Trigger

<When this debt should be addressed — what event, workflow need, or project
milestone makes it worth fixing>

## Priority

Low | Medium | High

## Related Docs

<Links to roadmap items, architecture docs, ADRs, specs, or IPC docs that
relate to this debt>
```

## Usage Notes

- Tech debt is not a roadmap item by default. Only promote it to a roadmap
  item when resolving it becomes a project-level target outcome.
- Update `docs/tech-debt/README.md` when adding, reprioritizing, or removing a
  debt item.
- When debt is resolved, delete the file and remove its entry from the README;
  do not keep a resolved-debt archive in `docs/tech-debt/`.
- If the resolution produced durable decisions, behavior changes,
  constraints, or maintenance guidance that are not obvious from code alone,
  update the owning docs in the same change.
- See [project-management-model.md](project-management-model.md) section 3.4
  (Issue — tech debt clarification) and
  [documentation-standard.md](documentation-standard.md) section 5.9 for the
  full tech debt rules.
