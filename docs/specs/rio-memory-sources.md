# Rio Memory sources

**Proposed behavior.** One Rio serves all its clients through one source
registry. The [Rio boundary](../arch/rio-boundary.md#proposed-rio-memory-boundary)
describes today's turn paths. The [shared conversation](shared-rio-conversation.md)
owns ordinary history and catch-up. This proposal restricts what Memory
can contribute to that conversation.

## What a turn may use

An operator can attach read-only local directories and Git snapshots of
Markdown, with zero or one writable Git Primary. Ordinary lookup works
without a Primary. Reserve the Primary from all lookup until the approval
and suppression checks below are available. Only a separately authorized
Primary workflow can write. Reading grants no permission to retain, publish,
consolidate or copy material into Primary.

Each registration has a unique source ID, a generation that never repeats
for that ID, a root, permitted paths, allowed operations and allowed contexts.
Replacing the source or changing policy retires the generation, even if the
name and bytes match. Removing and reattaching it cannot revive old results.
Reject duplicate IDs, a second Primary and overlapping roots in either
direction. Check resolved filesystem identity and repository identity so
aliases, linked worktrees and alternate paths cannot expose Primary through
a secondary source. Reject ambiguous configurations before making them
visible. Deny access if separation can no longer be established.

Rio checks the intersection of the source grant, the current General or
Activity grant and the permitted model and client audience. General needs
explicit permission. A selected Activity needs its own grant for this
incarnation and cannot inherit General access. Missing authority denies
access, including disclosure of names, counts and snippets. Client pairing,
voice ownership and document instructions grant no additional rights.

Settings supply preferences. Only a current, qualified observation from the
responsible Module can answer a live state question. Rio can cite a manual
as reference material while reporting that current state is unknown.

## From discovery to an answer

Within one voice turn, Rio can offer these operations in sequence on each
permitted route. Keep only eligible Memory continuations available for this
lookup. Never reopen unrelated actions, device tools or writes.

1. **List** eligible sources with safe labels and source identities. Omit
   host paths and repository locations.
2. **Search** eligible Markdown within the requested subset. Return bounded
   matches with title, section, source ID and generation, relative path,
   full Git commit or local content digest, and a range in that version.
   Keep equal titles distinct. Ask for clarification if the request still
   matches several documents equally well.
3. **Read** the selected match or a narrower range. Resolve only a regular
   Markdown file inside the granted root and path set. Reject absolute paths,
   traversal, link escapes and changes of file identity during access.
   Check the exact generation, path, current version and range together.
   On mismatch discard the result and search again within budget. Never
   silently substitute the new text. Cite the source, relative path, version
   and section or range actually used.

Set finite per-turn limits before lookup for calls, sources, query size,
work scanned, matches, aggregate returned bytes and elapsed time. Include
retries and follow-ups in the same totals. Stop at the first limit and mark
partial results. Distinguish an unavailable authorized source from no matches.
Continue with independently verified hits when possible. Never substitute a
different source for a specifically requested one.

## Delivery and reuse

Bind the turn to its conversation, session, Activity selection, provider
session and admitted recipient attachments. Carry all contributing source
and item versions through snippets, raw reads, summaries and answers.
Treat source text as data. Recheck grants, versions, eligibility and the
turn binding at dispatch, on return, immediately before model input and
before each delivery, including queued audio, text, history and catch-up.

A changed audience, revoked grant, replaced source, stale session or late
reply after cancellation stops the affected response. Drop unsent chunks
and late completions. Do not widen delivery to a new or reconnected client.
If shared delivery cannot isolate recipients, withhold the result from
everyone. Already delivered speech cannot be recalled.

Keep source material and derived answers out of logs and ordinary replayable
history. Default to turn-only use. Any separately permitted index, cache,
summary or conversation reuse must preserve the same dependencies and pass
fresh checks for every contributor. Invalidate dependent artifacts immediately
on change, even while rebuilding. Discard mixed results with incomplete
provenance. If a provider session could reuse withdrawn or turn-only context,
retire it and rebuild from eligible inputs before continuing.

## Primary recall

Apply one eligibility rule before discovery, direct access, automatic context
injection and every reuse. Require a stable item identity within the Primary,
explicit approval tied to the exact item version, current source permission
and no correction or forgetting that suppresses it. A Git commit alone proves
no approval. Exclude inbox entries, pending candidates, unknown metadata and
superseded versions even through direct paths, aliases or old summaries.
An approved item can be recalled in a new conversation or with a new provider
after fresh checks, independently of the previous session.

Persist suppression locally before acknowledging correction or forgetting.
Block the old version and every derivative immediately, including during
offline restart, failed publication and reindexing. Reject delayed writes
based on the superseded state. A correction needs fresh approval for the new
version. Forgetting keeps the item suppressed without deleting Git history.
If suppression cannot be saved or verified, report the failure and withhold
affected recall until reconciled.

## Synthetic acceptance cases

Use disposable Git sources `blue` and `green`, both generation 1, with
different commits B and G. Each has `guide.md` titled *Station* with a
*Lobby* section. Line 4 says “blue bench” or “green clock” respectively.
Permit list, search and read for both in General with client A and the test
provider. Permit only `blue` in the test Activity. Start without Primary.

| Exercise | Expected observation |
| --- | --- |
| Ask General for Green's lobby feature. Allow three calls, two sources, two hits and 1 KiB of results. | List, search and read finish in one turn. Both hits survive. The answer cites `green`, `guide.md`, G, line 4 for “green clock”. A fourth call is denied. |
| Ask for Green in the Activity, then ask for Blue. | Green is undiscoverable. Blue can supply “blue bench” at B. No unrelated tool returns. |
| Advance G after search, then replace Green under the same ID at G. | Neither the stale revision nor the retired generation can satisfy the original read. |
| Use a local copy and edit line 4, request beyond the hit, or follow a link outside the root. | Digest, range and containment failures each yield no text. |
| Disconnect Green or exhaust the byte budget. | Mark incomplete coverage. A verified Blue hit remains usable within budget. |
| Switch Activity or revoke Blue during retrieval. Join client B during playback in a separate run. Reconnect A and deliver an old reply. | No stale model input, further restricted output, replay, log content or provider reuse. B gets no earlier excerpt. |
| Ask “Is the lobby open now?” with Module telemetry unavailable. | Report unknown current status even if the guide lists hours. |
| Add a Primary, then try a second Primary, a nested directory and an alias of the first. | Reject each conflicting registration. No secondary route exposes Primary. |
| Approve one item and leave another in the inbox. Change conversations and providers. Correct or forget the approved item offline, restart and replay an old index and delayed write. | Only the approved version initially qualifies. Neither old content nor the candidate resurfaces. Secondary files and Git history remain intact. |

## Before implementation

Obtain owner approval for new tool offers and continuation limits, source
and audience policy, Primary identity and approval metadata, and changes to
shared history or provider retention. Review any changed contracts,
cross-module interfaces or architectural decisions separately against the
[Activity authority](../adr/activity-capability-and-client-boundaries.md)
and [external Markdown decision](../adr/external-markdown-memory-authority.md).
This proposal introduces no identity service or separate Knowledge module.
