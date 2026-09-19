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
Append-only. One entry per option, never edited or removed. A decision this
record once held and later abandoned is moved here with the reason.
- <option> — <why rejected or abandoned> — YYYY-MM-DD

## Consequences
What becomes easier, harder, or forbidden. Link to the module docs that
carry the implementation. State anything the decision requires that is not
yet true.

## Decision history
- YYYY-MM-DD — <what changed> — <why> — <verified PR or commit link>
- YYYY-MM-DD — created — <verified PR or commit link>
```

## Usage Notes

### Should this record exist?

Two tests (AFDS §5.7): someone outside the owning module has to live with the choice; and a newcomer would plausibly re-propose a rejected option. Two "no" answers mean no record. Implementation choices owned by one module (crate or type names, file layout, internal APIs) belong in that module's docs.

### One topic per record

Two records share a topic if either `## Decision` cannot be applied without reading the other. Decisions that can change independently are separate records. When one record absorbs another, the absorbing record appends the absorbed record's history lines verbatim plus one provenance line `absorbed <slug>`, and the absorbed record is deleted and listed under Deleted records in [docs/adr/README.md](../adr/README.md) in the same PR (AFDS §5.7).

### Filename is the slug

The filename is the record's identity (AFDS §8.1): two to eight lowercase hyphen-separated segments, no dates, no version marker for the record itself, no release-phase or milestone vocabulary. Name the *topic*, not the outcome, so the file stays accurate if the decision changes. Litmus test: replace `## Decision` with any entry from `## Rejected alternatives`; the filename should still fit.

Pairs from this repository's own domains, topic first:

- `ipc-authentication`, not `ipc-auth-token` (a token is the chosen mechanism)
- `core-rio-audio-transport`, not `dedicated-audio-websocket` (the second socket is the outcome)
- `telemetry-snapshot-ownership`, not `single-bios-write-path` (the write path is the answer)
- `network-config-resolution`, not `network-config-single-resolve`

Rename only with `git mv`, in a dedicated PR that repoints every reference, appends the history line `renamed from <old slug>`, and changes nothing else in the record, so that `git log --follow` still recovers the old name (AFDS §8.1). Deleting and recreating under a new name is not a rename; a rename never resets `## Decision history`.

### No status field

A record on the default branch is in force. If the record merges ahead of the code that implements it, `## Consequences` says what is not yet true and the implementing PR removes that clause. There is no `Proposed`, `Superseded`, or `Retired`: proposals are pull requests, a replaced decision is an edit to its topic record, and an obsolete record is deleted in the PR that makes it obsolete and listed under Deleted records (AFDS §5.7).

### Decision history

Grammar checked at review: `- YYYY-MM-DD — <what changed> — <why> — <verified PR or commit link>`. The `created` line carries only its date and verified provenance link. Use the PR link when it is the available evidence; a commit link is permitted when it is the actual recoverable evidence for the change. Do not invent a future, self-referential, or unsupported citation. Provenance lines (`absorbed <slug>`, `renamed from <slug>`) carry the date, the provenance text, and a verified provenance link.

A PR that edits `## Decision`, `## Rationale`, or `## Rejected alternatives` appends exactly one new change-summary line; provenance lines and history copied from an absorbed record are additional and exempt. Edits confined to `## Context`, `## Consequences`, links, or formatting need no line (AFDS §5.7).

Write the line for the reader who wants to know why, not that:

- bad: `- 2026-03-01 — updated — clarity — #123` (satisfies the grammar, says nothing)
- good: `- 2026-03-01 — token now travels in a header, not the query string — query strings leak into logs — #123`

### Append-only, never tidied

`## Rejected alternatives` and `## Decision history` are never edited or reordered, including entries for a decision the record once held. One exception: when a linked record is renamed or deleted, the link destination is repointed; the option, reason, and date stay as written. When a rejected option is adopted again, its entry stays, the option it displaces gets a new entry, and the history line records the reversal (AFDS §5.7).

### Link, never restate

Shape and behavior live in `contracts/` and `docs/specs/`; the record cites them. Litmus test: if a sentence would go stale when a schema field is renamed, it belongs in the contract, and the record should link to it instead.

### A record that moves a documentation source of truth

If the decision changes which artifact is authoritative for a kind of documentation (for example which type system owns a contract shape), the same PR amends AFDS so the exception is stated where readers look for the rule (AFDS §2 principle 11).

### Conventions

- `## Related` is permitted as the last section and holds links only (AFDS §5.7).
- Dates are `YYYY-MM-DD`.
- PR and commit links are allowed in the body; every history line uses the verified PR or commit link that actually evidences the recorded change.
- Cite other records by linking the file inside Markdown; outside Markdown, cite the repository path `docs/adr/<slug>.md` (AFDS §5.7).
