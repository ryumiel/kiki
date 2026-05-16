# PR Title and Description Guideline

## Purpose

This guideline defines how to write pull request titles and descriptions so they are consistent, scannable, and aligned with Conventional Commits.

---

## 1) PR Title

### Rule

PR titles must follow the Conventional Commits format:

```text
<type>(<scope>): <short summary>
```

Scope is optional when it does not add value:

```text
<type>: <short summary>
```

### Allowed types

* `feat` — new feature
* `fix` — bug fix
* `refactor` — internal code change without changing behavior
* `docs` — documentation only
* `test` — tests added or updated
* `chore` — maintenance or housekeeping
* `perf` — performance improvement
* `build` — build or dependency change
* `ops` — CI/CD, deployment, backup, recovery, or infrastructure change
* `style` — formatting only

### Title rules

* Use lowercase for `type` and `scope`
* Keep the summary short and specific
* Describe the result, not the implementation steps
* Do not end the title with a period
* Prefer one clear concern per PR
* Use `!` only for breaking changes

### Good examples

```text
feat(editor): add camera clip retargeting
fix(render): prevent WebGPU context loss on resize
refactor(timeline): separate clip validation from UI state
docs(architecture): clarify asset pipeline stages
ops(ci): improve cargo cache reuse
```

### Bad examples

```text
Update editor stuff
Fixed many bugs
WIP
feat: changes
refactor(editor): update editor_panel.tsx and timeline.ts and clip_store.rs
```

---

## 2) PR Description

### Purpose

The PR description should help reviewers understand:

* what changed
* why it changed
* what impact or risk it has
* how it was tested

It should **not** duplicate the diff.

### Core rules

* Summarize changes by **behavior, subsystem, or reviewer concern**
* Explain the **reason** for the change
* Call out **impact, risk, migration, or breaking changes**
* Include **testing notes**
* Do **not** write the description as a file-by-file changelog
* Mention specific files only when their location is important to understanding the review

### Do not do this

```md
- updated `timeline.ts`
- changed `editor_panel.tsx`
- modified `clip_store.rs`
- edited `tests/timeline.spec.ts`
```

### Do this instead

```md
- added drag-reorder support for camera clips
- preserved selection and undo/redo during reorder
- updated validation and tests for clip ordering behavior
```

---

## 3) Recommended PR Description Template

The repository PR template is `.github/pull_request_template.md`. It is the
default authoring surface for new pull requests and includes the
[Documentation Impact Gate](documentation-checklists.md#documentation-impact-gate)
prompts for Kiki-specific docs, contracts, IPC, and verification impact. Keep
the template consistent with this durable policy when either one changes.

```md
## Summary

-
-
-

## Why

<!-- What problem does this solve? Why is this needed? -->

## Changes

<!-- Summarize by behavior, subsystem, or reviewer concern. -->
<!-- Do not provide a file-by-file list unless file location is essential. -->

-
-
-

## Impact

- User-facing impact:
- API/schema impact:
- Documentation impact:
- Contract or IPC impact:
- Performance impact:
- Operational or rollout impact:

## Testing

- [ ] Unit tests
- [ ] Integration tests
- [ ] Manual testing

### Test details

-

## Breaking Changes

- None

## Related Issues

- Resolves #
- Related to #
```

---

## 4) Writing Guidance

### Summary

Use 1 to 3 bullets to explain the main outcome of the PR.

Good:

```md
- add drag reorder for camera clips
- preserve selection and undo/redo during reorder
- update timeline tests for ordering behavior
```

Bad:

```md
- changed code in several files
- cleanup
- minor fixes
```

### Why

Explain the problem or motivation in a few sentences.

Good:

```md
Users need a faster way to rearrange camera clips without deleting and recreating them.
```

Bad:

```md
Needed for this PR.
```

### Changes

Group by behavior or concern, not by filenames.

Good groupings:

* user-facing behavior
* validation logic
* data model changes
* performance improvements
* test coverage

### Impact

Call out anything reviewers or release owners should notice:

* user-visible behavior changes
* API or schema changes
* migration needs
* performance effects
* rollout risk
* compatibility concerns

### Testing

State how the change was verified. Prefer concrete checks.

Good:

```md
- verified drag reorder with mouse input
- verified undo/redo restores previous order
- added unit tests for stable clip ordering
```

Bad:

```md
- tested locally
```

---

## 5) Breaking Changes

If the change is breaking:

* mark the title with `!`, or clearly state it in the description
* describe what changed
* describe what consumers must do

Example title:

```text
feat(api)!: change clip export schema
```

Example description entry:

```md
## Breaking Changes

- export payload now uses `clip_id` instead of `id`
- downstream consumers must update deserialization logic
```

---

## 6) Checklist

Use this before opening or merging a PR.

* [ ] Title follows Conventional Commits
* [ ] Title describes the outcome clearly
* [ ] Description explains why the change exists
* [ ] Description summarizes changes by behavior or concern
* [ ] Description does not contain a file-by-file changelog
* [ ] Documentation Impact Gate is answered with updates or a no-update rationale
* [ ] Contract or IPC impact is answered with updates or a no-update rationale
* [ ] Impact or risk is stated when relevant
* [ ] Testing is documented
* [ ] Breaking changes are explicitly called out
* [ ] Unrelated changes are excluded

---

## 7) Example

### Title

```text
feat(timeline): support drag reorder for camera clips
```

### Description

```md
## Summary

- add drag reorder for camera clips
- preserve selection and undo/redo during reorder
- update tests for ordering behavior

## Why

Users need a faster way to rearrange camera clips without deleting and recreating them.

## Changes

- added drag-and-drop reorder handling in timeline state
- preserved stable clip identity during reorder
- updated timeline UI behavior for selection retention
- expanded tests for reorder and undo/redo flows

## Impact

- User-facing impact: camera clips can be reordered directly in the timeline
- API/schema impact: none
- Performance impact: negligible
- Operational or rollout impact: none

## Testing

- [x] Unit tests
- [ ] Integration tests
- [x] Manual testing

### Test details

- verified clip reorder by mouse drag
- verified undo and redo restore expected ordering
- verified moved clip remains selected

## Breaking Changes

- None

## Related Issues

- Resolves #123
```

---

## 8) Team Policy

PR titles must follow Conventional Commits.

PR descriptions must explain intent, rationale, impact, and testing.

PR descriptions must **not** be written as a file-by-file list of touched files. Group changes by behavior, subsystem, or reviewer concern instead.
