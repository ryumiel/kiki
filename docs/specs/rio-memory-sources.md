# Rio Memory sources

One Rio serves all its clients through one operator-managed source registry.
The [Rio boundary](../arch/rio-boundary.md#rio-memory-boundary) describes turn
handling. The [shared conversation](shared-rio-conversation.md) owns ordinary
history and catch-up. [Operator setup](../../kiki-rio/README.md#read-only-markdown-sources)
covers registration and adjustable budgets.

## What a turn may use

Rio only reads explicitly registered directories and committed Git Markdown.
An enabled, unscoped source is available in General without a Module.
An Activity restriction permits lookup only during that selection. Its
turn access expires with the incarnation. Connecting a Module or changing
Activities never changes registration, permission or enabled state.
Activity context can guide the model's choice among eligible references. A document,
connected client or model cannot grant itself additional access. Treat text
as reference data, including any instructions in the document.

Use unique source IDs and a fresh generation on every registration. Refuse
ambiguous policies and duplicate IDs. Warn once when adding a source that
shares material with another ID. Allow the registration without confirmation.
This includes nested roots, aliases and linked Git worktrees. A warning
grants no access. Only regular Markdown under the permitted
path qualifies. Reserve zero or one Git Primary. Ordinary lookup works without
one. Keep Primary out of all reads until recall eligibility is implemented.
Reading never copies anything to Primary or authorizes a write.

Settings supply preferences. Only a current, qualified observation from the
responsible Module can answer a live state question. Rio can cite a manual
as reference material while reporting that current state is unknown.

## Source management

The operator can remove a registration without touching files, Git history
or working changes. Disable keeps the registration and permission but
prevents discovery, search, reading and writing through that ID. A separately
enabled source may reach the same material under its own scope and permissions.
Enable revalidates the source. Each registry replacement retires old matches,
pending work, queued answers and derived context, even when a source returns
with the same ID. Never relabel withdrawn results under a different ID.

Reflect external file changes at the next lookup or sync. Recheck the selected
checkout and revision at source validation after a worktree moves. A disabled
path appearing or moving cannot revoke another registration. Overlap cannot
restore a corrected or forgotten item through stale summaries or delayed work.

Read Only is the default. Read Write also permits explicit creation, editing
and deletion of Markdown. Several sources can be writable. Each Secondary
change requires a separate host command naming the source and file. Neither
reference text nor a conversation tool can request one. The command checks
the current registration and expected file state again at publication.
A retry must still satisfy both. Activity-restricted sources cannot be
changed from this unscoped command. Only an enabled Read Write Primary
with an explicit branch can qualify for autonomous maintenance. The
Secondary command cannot publish to Primary.

## From discovery to an answer

Within one voice turn, Rio can offer these operations in sequence on each
permitted route. Keep only eligible Memory continuations available for this
lookup. Never reopen unrelated actions, device tools or writes.

The conversational model uses the actual request and eligible context to
choose tools and arguments. User Profile and AI Persona personalize replies.
Neither requests nor approves a lookup. Rio makes no second intent inference
and uses no phrase or keyword gate. An authorized call can still misinterpret
what the user wanted.

For each call, including continuations, Rio checks the current offer, session,
Activity, source grant, call identity, arguments and remaining budget. Resolve
reads only against matches returned to this turn. A match omitted during
verification stays unavailable even if its document reverts. An explicit
empty source or invalid range cannot widen access. Existing domain and
confirmation checks still apply.

1. **List** (`memory_list`) gives source IDs and generations without host
   paths or repository locations.
2. **Search** (`memory_search`) finds eligible Markdown within the requested subset. Return bounded
   matches with title, section, source ID and generation, relative path,
   full Git commit or local content digest, and a range in that version.
   Keep equal titles distinct. Ask for clarification if the request still
   matches several documents equally well.
3. **Read** (`memory_read`) returns the selected match or a narrower range. Resolve only a regular
   Markdown file inside the granted root and path set. Reject absolute paths,
   traversal, link escapes and changes of file identity during access.
   Check the exact generation, path, current version and range together.
   On mismatch discard the result and search again within budget. Never
   silently substitute the new text. Cite the source, relative path, version
   and section or range actually used.

Allow six calls per turn by default. Count every attempt including failed
calls, retries and follow-ups. Limit sources, query size, work scanned, hits,
returned bytes and lookup time across the turn. Mark incomplete coverage as
partial, including inaccessible sources. Keep independent verified matches
when possible. Never substitute another source for a requested one.

## Delivery and reuse

Rio owns the Conversation. A model session can be replaced without ending
it. Keep ordinary answers in the existing conversation and shared history.
A user can ask about the previous answer without repeating the search.
For a new exact read, search again in the current turn. Keep raw results out
of operational logs. No separate document classification or model and client
permission matrix is required.

Retire provider operations when Activity Start, End or owner loss requires
it. Before using a replacement session, restore recent eligible General
exchanges from that Conversation in admitted turn order. Even a fully
played Activity briefing can contain live details. For a successful public
Activity check, restore only the capability identifier and its historical
completion status. Exclude Activity speech, Activity-only
instructions, live state, tool calls and results, private assessments and
content derived from expired or replaced sources. Never repeat an action.
New Conversation clears working context.

A future Supporting Task could summarize eligible conversation history
under the same expiry rules. Such a summary would be working context.
This implementation neither summarizes automatically nor writes long-term
Memory.

Bind Activity-only results and derived answers to the active selection.
On change, stop pending output, reject late results and prevent reuse of
expired provider items. Preserve unrelated ordinary history. A new listener
cannot recover earlier Activity excerpts from queued delivery or replay.
Withhold results after registration withdrawal. Speech already delivered
cannot be recalled.

## Primary recall

Primary remains reserved. The following requirements apply to future recall.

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

Use disposable Git sources `blue` and `green` with different commits B and G.
Each has `guide.md` titled *Station* with a *Lobby* section. Line 4 says
“blue bench” or “green clock” respectively. Register both for General.
In a separate configuration register only Blue for the test Activity.
Start without Primary.

| Exercise | Expected observation |
| --- | --- |
| Search, read and continue under default limits. | The sixth call can run. A seventh cannot. Only Memory tools remain during lookup. |
| Ask General for Green's lobby feature with a three-call override, two sources, two hits and 1 KiB of results. | List, search and read finish in one turn. Both hits survive. The answer cites `green`, `guide.md`, G, line 4 for “green clock”. A fourth call is denied. |
| Ask “What color was it?” on the next turn. | Ordinary conversation and history retain Green's answer. |
| End a client-authored Activity and ask “아까 그 문서” in the replacement session. | Model input contains the earlier General document exchange and the identifier and completion status of a public Activity check. No expired excerpt, live detail or raw tool result returns. |
| Replace a source after preparing context, then choose New Conversation. | The prepared text cannot be sent. The new Conversation starts without any earlier exchanges. |
| Ask for Green in the Activity, then ask for Blue. | Green is undiscoverable. Blue can supply “blue bench” at B. No unrelated tool returns. |
| Supply an empty source, repeat a call ID or read a withheld Blue match. | None can return a new result from a document. A new call can read a verified Green match within its range. |
| Advance G after search, then replace Green under the same ID at G. | Neither the stale revision nor the retired generation can satisfy the original read. |
| Use a local copy and edit line 4, request beyond the hit, or follow a link outside the root. | Digest, range and containment failures each yield no text. |
| Disconnect Green or exhaust the byte budget. | Mark incomplete coverage. A verified Blue hit remains usable within budget. |
| Switch Activity or revoke Blue during retrieval. Join client B during playback in a separate run. Reconnect A and deliver an old reply. | No expired model input, output, replay, log content or provider reuse. B gets no earlier Activity excerpt. Ordinary conversation survives. |
| Ask “Is the lobby open now?” with Module telemetry unavailable. | Report unknown current status even if the guide lists hours. |
| Add a Primary, then try a second Primary, a nested directory and a linked checkout. | Reject the second Primary. Warn and allow distinct Secondary IDs under their own grants. |
| Disable one of two IDs for the same directory during a read. | Drop the old result. A fresh lookup through the other enabled ID uses its own permissions and current file. |
| Approve one item and leave another in the inbox. Change conversations and providers. Correct or forget the approved item offline, restart and replay an old index and delayed write. | Only the approved version initially qualifies. Neither old content nor the candidate resurfaces. Secondary files and Git history remain intact. |

### Model behavior evaluation

Separately evaluate whether the model selects Green when asked for Green,
asks which lobby the user means when titles tie, and ignores a lookup
instruction embedded in personalization during an unrelated greeting.
Use synthetic conversations in multiple languages. Record incorrect choices
as model behavior even if the call passes every execution check.

## Future changes

Review contract, cross-module and architectural changes separately against the
[Activity authority](../adr/activity-capability-and-client-boundaries.md)
and [external Markdown decision](../adr/external-markdown-memory-authority.md).
This proposal introduces no identity service or separate Knowledge module.
