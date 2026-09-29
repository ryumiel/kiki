# Decision Record Template

Use this template for decisions with cross-module or long-lived consequence: choices someone outside the owning module has to live with, or whose rejected options a newcomer would plausibly re-propose. The model (one living record per topic, edited in place, no status field) is defined in [documentation-standard.md](documentation-standard.md) §5.7; this file is the template and its usage notes.

## Template

```markdown
# <Decision topic, as a noun phrase>

## Context
What forces this decision. Link to the spec, contract, or architecture doc
that owns the shape; do not restate it.

## Decision
The current decision, stated so a reader can act on it. If it is not yet
implemented, say so in Consequences.

## Rationale
Why this over the rejected alternatives, as of the current decision.

## Rejected alternatives
Options whose tradeoffs help explain the current choice.
- <option> — <why rejected relative to the current decision>

## Consequences
What becomes easier, harder, or forbidden. Link to the module docs that
carry the implementation. State anything the decision requires that is not
yet true.
```

## Usage Notes

### Should this record exist?

Two tests (AFDS §5.7): someone outside the owning module has to live with the choice; and a newcomer would plausibly re-propose a rejected option. Two "no" answers mean no record. Implementation choices owned by one module (crate or type names, file layout, internal APIs) belong in that module's docs.

### One topic per record

Two records share a topic if either `## Decision` cannot be applied without reading the other. Decisions that can change independently are separate records. When one record absorbs another, integrate its still-applicable decision, rationale, consequences, and relevant alternatives into the absorbing record, and the absorbed record is deleted and listed under Deleted records in [docs/adr/README.md](../adr/README.md) in the same PR (AFDS §5.7).

### Filename is the slug

The filename is the record's identity (AFDS §8.1): two to eight lowercase hyphen-separated segments, no dates, no version marker for the record itself, no release-phase or milestone vocabulary. Name the *topic*, not the outcome, so the file stays accurate if the decision changes. Litmus test: replace `## Decision` with any entry from `## Rejected alternatives`; the filename should still fit.

Pairs from this repository's own domains, topic first:

- `ipc-authentication`, not `ipc-auth-token` (a token is the chosen mechanism)
- `core-rio-audio-transport`, not `dedicated-audio-websocket` (the second socket is the outcome)
- `telemetry-snapshot-ownership`, not `single-bios-write-path` (the write path is the answer)
- `network-config-resolution`, not `network-config-single-resolve`

Rename only with `git mv`, in a dedicated PR that repoints every reference and changes nothing else in the record, so that `git log --follow` still recovers the old name (AFDS §8.1). Deleting and recreating under a new name is not a rename. Git preserves the rename trail without an entry in the record.

### No status field

A record on the default branch is in force. If the record merges ahead of the code that implements it, `## Consequences` says what is not yet true and the implementing PR removes that clause. There is no `Proposed`, `Superseded`, or `Retired`: proposals are pull requests, a replaced decision is an edit to its topic record, and an obsolete record is deleted in the PR that makes it obsolete and listed under Deleted records (AFDS §5.7).

### Keep the current decision readable

Update the decision, rationale, consequences, and relevant alternatives together.
Retain an abandoned option when its tradeoffs help explain the current choice;
revise or remove an alternative that no longer applies. Do not retain a newly
adopted option as rejected merely to record a reversal. Dates are not required.

Git commits and PRs own chronological change history. Do not add a changelog,
a dated change-summary entry, or a placeholder for future provenance. Editing
this record requires no link to the PR or commit carrying that edit. Use the
[ADR index retrieval guide](../adr/README.md#finding-deleted-or-renamed-records)
to find previous versions and follow renames.

### Link, never restate

Shape and behavior live in `contracts/` and `docs/specs/`; the record cites them. Litmus test: if a sentence would go stale when a schema field is renamed, it belongs in the contract, and the record should link to it instead.

### A record that moves a documentation source of truth

If the decision changes which artifact is authoritative for a kind of documentation (for example which type system owns a contract shape), the same PR amends AFDS so the exception is stated where readers look for the rule (AFDS §2 principle 11).

### Conventions

- `## Related` is permitted as the last section and holds links only (AFDS §5.7).
- Dates are `YYYY-MM-DD`.
- Optional PR and commit links may support decision rationale; cite actual evidence.
- Cite other records by linking the file inside Markdown; outside Markdown, cite the repository path `docs/adr/<slug>.md` (AFDS §5.7).
