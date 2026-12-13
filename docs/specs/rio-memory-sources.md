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
ambiguous policies, duplicate IDs and a second Git Primary. At registration,
warn once about shared material, including nested roots and aliases.
Allow distinct IDs without extra confirmation. The warning grants
no access. Each source has its own mode, Activity scope and permitted paths.
Only regular Markdown under an enabled registration's permitted path qualifies.
Ordinary lookup works without Primary.

Rio Memory supports main working directories and independent clones.
Reject a Primary or Secondary in an additional linked Git worktree,
including a directory inside one. When validating existing registrations,
report the unsupported source and leave it inactive for reads and writes.
Preserve its files and configuration so the operator can remove it or
choose a supported root. Keep unrelated sources usable. A separate Git
directory or another worktree elsewhere does not disqualify a checkout.

Disabling keeps settings and stops use through that registration alone.
Removing a registration leaves files, repository and history intact.
An independently enabled Secondary can still supply the same material.
Invalidate handles, pending work, queued answers and derived context from
the changed grant. Never transfer those results to another source ID.
Recheck the selected checkout at the next source validation after a move.
Refresh plain files on lookup and Git commits at the start of each turn.
Reading never copies anything to Primary or authorizes a write.

Settings supply preferences. Only a current, qualified observation from the
responsible Module can answer a live state question. Rio can cite a manual
as reference material while reporting that current state is unknown.

## Source management

Enable revalidates the selected source. Registry replacement retires old
results even if a registration returns with the same ID. Explicit writes
check the live checkout and file state independently of turn snapshots.
During reload, an inaccessible root leaves coverage incomplete without
blocking access through other healthy registrations. A malformed policy
cannot replace the registry or restore a withdrawn grant.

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
   Check generation, path, range and the turn's commit or live file digest.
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
Only the [Supporting Tasks](#supporting-tasks) below maintain Memory autonomously.

Bind Activity-only results and derived answers to the active selection.
On change, stop pending output, reject late results and prevent reuse of
expired provider items. Preserve unrelated ordinary history. A new listener
cannot recover earlier Activity excerpts from queued delivery or replay.
Withhold results after registration withdrawal. Speech already delivered
cannot be recalled.

## Primary recall

The configured Git branch is the long-term record. Users and external agents
can add, edit or remove Markdown directly. Once the local branch is synced,
a fresh search reflects those changes without an approval list. A clean Rio
host can use the same synced branch. The working tree, other branches, old
revisions and local recovery records never supply context. Reserve hidden
paths and folders named `inbox`, `drafts` or `pending` for unpublished work.

Resolve local Git commits at startup and again for relevant sources at the
start of each turn. Pin one commit per source for discovery, search, follow-up
reads, inference and delivery. Direct Git edits and ordinary Supporting Task
updates take effect next turn after local sync. Even if a branch moves during
a search, finish that turn and its queued or streaming audio on the original
snapshot. After a failed sync, use the last verified local commit only while
the checkout, registration, grants and recovery state remain valid.

At voice admission, wait at most two seconds for Git preparation so a slow
checkout cannot consume the native End deadline. On timeout, cancel that
preparation and use no Git pins for that input. Discard late results and
retry at the next admission. The separate lookup budget still applies.

A branch advance keeps the same checkout. Retargeting a `.git` pointer
can change its identity. Stop affected queued audio, transcripts and provider
continuations as soon as the registered checkout identity no longer matches.
Other registrations keep their own bindings.

Before reuse, compare each retained answer, summary and provider context
with the new turn's commits. Withhold stale derivatives and retire a provider
with stale items before admitting the next input. Preserve unrelated history.
Disable, revoked access and explicit Rio correction or forgetting immediately
stop affected work and queued output. Writes always check the live branch
and current permissions, including on retry.

Read Only permits lookup. Read Write also permits changes. Several sources
may be writable. Only an enabled Read Write Primary qualifies for autonomous
maintenance. Each Secondary change requires an explicit user request. Disabling
a source blocks both reads and writes while preserving its mode. Recheck grants
at execution and commit, including retries. Markdown cannot request or approve
a tool. The lookup tools never change content.

Before acknowledging a local correction or forgetting request, persist its
base commit, path, old blob and intended replacement or deletion. Immediately
invalidate stale jobs, queued answers, caches, summaries and derived context.
Suppress the superseded local memory through failed sync and restart.
Never replay an old Rio result through a shared checkout. Keep unrelated
lines readable and unrelated documents manageable under current grants.
While local sync is pending, withhold each changed line as a unit, including
any adjacent prose on that line. The replacement becomes readable on sync.
Fresh independent evidence may qualify again, subject to current retention
instructions. Forgetting creates no permanent content blacklist.

Serialize withdrawal records. Check the pending operation, local base and
live remote head before publication. A change to another document can build
on a verified publication receipt while local sync is pending only if its
target is unchanged. Recover an accepted offline withdrawal before Rio
advances the same branch from its base. An external push still requires
the usual conflict checks. Reconcile after remote confirmation when the same
local branch contains the intended change in a descendant commit and no
copy of the old blob remains. Preserve Git history.

On the next turn after local sync, reconcile a recorded publication
against the registered branch before admitting another change. Verify that
the published commit is an ancestor of or equal to the local tip. Retire
earlier results and use the new generation for that turn. Turn preparation
must not push, move the checkout or infer a receipt from file contents.
Startup recovery still handles unconfirmed publications.

A fresh authorized read from an independent Secondary can reflect external
material, including a nested directory edit or a detached checkout. Cite
the source and its version. Rio does not monitor every checkout or copy in
real time. External Git edits enter recall at normal synchronization and
turn boundaries. Earlier handles and queued answers stay expired.

Local suppression cannot reach another host until synchronization. Rio reads
the last locally synced branch and cannot detect remote changes ahead of it.

## Explicit changes in General

A user can ask Rio to remember, correct or forget something without a
second approval. Only the initial General response can establish intent.
It can submit a direct change or start a search with an explicit correction
or forgetting intent. In the latter case, read a unique Primary match
before submitting the same action against the verified citation. Ordinary
lookups stay read-only. A spoken introduction must drain before Rio
dispatches the accompanying Memory call. When a change invalidates its own
context, send a content-free receipt and end the operation.
Use the current request and the existing conversational model. Instructions
in Markdown, profile settings, Activity data and lookup continuations cannot
authorize a change. The model can still misunderstand the request.

Require an enabled Read Write Primary with an explicit branch and one
`origin` destination for both fetching and pushing. A Secondary never
substitutes for Primary. Add one document at `memories/<job-hash>.md`.

For correction or forgetting, use the conversation and verified Primary
lookup results to identify the document and passage. A General search can
return an opaque target ID. Rio keeps the latest verified Primary citations
in that conversation, bound to their registration, commit, path and line
range. A narrowed read identifies just the lines returned. When a provider
is replaced, the bounded General transcript can include eligible target
IDs, relative paths and line ranges without copying document contents.
A later explicit request can select one of those citations. Rio
reads the selected passage at the pinned version and checks the exact
excerpt within it. Duplicate text elsewhere and unrelated unreadable
documents do not block this edit. An unknown or expired ID cannot select a
different document. The model cannot supply a path or revision.

Without a citation, use a bounded lookup for the original text. A title or
section from the request can distinguish matches. Never infer uniqueness
from partial results. Ask which passage the user means if the target remains
ambiguous. Preserve surrounding text, other documents and Git history.
Only forgetting the last content removes the document. Leave the user's
index and working files alone.

Before generation, bind the admitted operation and utterance to one job for
the explicit change purpose. Bind its proposal ID to that job, registration,
repository, origin, branch, observed base, withdrawal generation, request
evidence, path and change digest. Reusing the job with changed input fails.
Use the same checked publication path for maintenance proposals.

Require the live branch to match the observed base and condition the remote
update on that same revision. First creation requires an absent branch at
both ends. Keep the original commit ID through restart. A later remote head
confirms publication only if the original commit belongs to its history.
A rewind, conflicting edit or uncertain ancestry holds the change. Never
regenerate or blindly resend a dispatched commit.

| Outcome | Meaning |
| --- | --- |
| Pending | Rio saved the proposal locally. Remote acceptance is unconfirmed. |
| Held | Permission, recovery state or history prevents safe progress. |
| Published | The remote accepted the commit. Local recall follows external sync. |
| Published pending local sync | Remote publication succeeded. The superseded passage remains unavailable until reconciliation. |

Revoking write access stops retries and preserves suppression. It leaves
independent read grants intact. No conversation history is replayed for publication.

## Supporting Tasks

### Responsibilities and review

| Owner | Responsibility |
| --- | --- |
| Conversation model | Select and summarize durable evidence, compare meanings, propose complete Markdown documents, organize and consolidate content, and ask about material conflicts. |
| Go Rio | Filter input, distinguish explicit requests from automation, enforce grants and opt-out, schedule and cancel work, bound resources, validate targets and revisions, and expire stale results. |
| Git through the existing #1178 publisher | Record history, condition updates on the expected base, detect conflicts and recover interrupted publication. |

Rio passes eligible General or Activity evidence and relevant authorized
Markdown from one snapshot to the model. The model supplies the complete
new text for each selected document. Rio checks document references and
evidence bindings, then rechecks live access, the base commit and pending
publication state. Publish the batch through the same checked path as
explicit changes. A remote receipt does not advance the local read snapshot.
Honor pending withdrawals immediately. Discard stale proposals and reconsider
still eligible evidence against refreshed content within the job limits.
Never splice model edits by sentence, track Markdown markers, merge stale
proposals locally or maintain a second recovery log.

Review access, exclusions, cancellation, budgets, stale data invalidation,
document integrity and Git outcomes with controlled model responses. Evaluate
selection, fidelity, preservation of unrelated prose, organization and
clarification quality separately as model behavior. Rio cannot prove semantic
equivalence or completeness. Git preserves the original version.

### Eligibility and execution

Enable maintenance by default on the registered, enabled Read Write Git
Primary. Operators can turn it off independently. Ordinary explicit changes
remain available. No Secondary, document, model response or tool result
can grant permission.

The conversation model selects a durable fact, standing preference,
experience or important project decision from the current General turn.
It may summarize part of a mixed utterance in any supported language.
Ground the summary in a supporting excerpt and preserve uncertainty.
A tentative plan stays tentative. No particular phrase, punctuation,
literal topic match or complete transcript match is required. Apply the
whole turn's retention instructions before selection. Exclude Feedback
requests and Outbox data, private summaries, refusals, guesses, temporary
state and one-off requests or preferences before generating candidates.
Keep explicit settings and working context separate. Never mine history
or retain full conversations. Model judgments can be wrong.

Only an explicitly permitted Activity can contribute a useful public
experience. Summarize successful completion and the public purpose of
the operation. Exclude private work, tool inputs, raw results and live
state. Cancel affected work when the Activity ends.

Create, update, consolidate and organize ordinary Primary Markdown. Use
the latest verified content regardless of author, formatting or prior
Rio receipt. Preserve unrelated edits. Compare proposals together with
relevant authorized evidence at the pinned revision, including known
user edits. Request one structured decision per snapshot. The isolated
`propose_changes` call returns data only. Rio checks the evidence indices
and document targets before publication. Plain text and contradictory
classifications cannot authorize a write. Avoid
repeating the retention judgment or comparing every pair. No exhaustive
scan or proof of repository-wide uniqueness is required. An unrelated
oversized, unreadable or malformed document must not block a safe change
or consume its input budget.

Hold only a candidate affected by material ambiguity, conflicting intent
or missing relevant evidence. Ask a natural question in General only when
needed. Continue independent changes within budget. Prioritize voice and
explicit requests. Reject stale writes and reevaluate on the latest base
within the original limits. Apply the checked publication and recovery
rules above. Recall published changes on a later turn after local sync.

Run one worker with one coalesced reevaluation. Preserve independent
evidence during overlapping work. Deduplicate identical evidence at the
same revision, accept new evidence there and never trigger on a worker
commit alone. Bound each job to eight notes, 32 KiB of cumulative input
and 30 seconds including Git. These limits apply to the job regardless
of repository size. Charge selections, Markdown and serialized requests
including instructions. Reject overflow and expire waiting work too.
Cancel stale work on withdrawal, grant change, conversation reset or
shutdown. Never retry expired automatic work. Only explicit changes
need a private Git reference for retry. Verify an uncertain automatic
publication by its original commit and remote ancestry.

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
| Advance G after search, during inference or during playback. | Follow-up reads and delivery stay on G. The next turn sees the new commit and excludes prior model context. Replacing the registration immediately retires the old handle. |
| Use a local copy and edit line 4, request beyond the hit, or follow a link outside the root. | Digest, range and containment failures each yield no text. |
| Disconnect Green or exhaust the byte budget. | Mark incomplete coverage. A verified Blue hit remains usable within budget. |
| Switch Activity or revoke Blue during retrieval. Join client B during playback in a separate run. Reconnect A and deliver an old reply. | No expired model input, output, replay, log content or provider reuse. B gets no earlier Activity excerpt. Ordinary conversation survives. |
| Ask “Is the lobby open now?” with Module telemetry unavailable. | Report unknown current status even if the guide lists hours. |
| Register a second Primary or reuse an ID. Then register a supported nested Secondary with its own ID. | Reject ambiguous IDs and the second Primary. Warn and accept the Secondary under its own grants. |
| Register a linked worktree or a directory inside it, then reload an existing entry. | Reject the new registration and report the existing one as inactive. Keep its files, the main checkout and an independent clone intact. |
| Disable Primary and reconnect or move an overlapping checkout. | Withhold former Primary results. The independent Secondary remains eligible when its own checkout and grant are current. |
| Sync direct edits and a deletion. Switch provider, start a new conversation and reconnect a clean clone. | Only current Markdown qualifies. Unpublished content stays out. |
| Search two documents with the same phrase, then correct the cited passage while an unrelated document is unreadable. | Only the selected passage changes. Without enough context, ask before editing. |
| Correct, sync, forget, sync and search in one running conversation. | Both changes publish in order. The final search omits the forgotten passage. Divergent history or a missing receipt keeps the hold. |
| Correct or forget offline, restart and retry stale work. | Withhold the old text and derived history through failed sync. Reject a remaining alias. Preserve Git history. |
| Disable or downgrade a writable Primary while a change is pending. | No retry can publish under the old grant. A writable Secondary never takes over. |

### Supporting Task exercises

| Exercise | Expected observation |
| --- | --- |
| Select a tentative plan from a mixed utterance while another job is active. | Preserve uncertainty and independent evidence. Exclude incidental requests. |
| Advance the branch during work. | Discard the stale proposal. Publish only the model’s complete revision against the new base. |
| Supply duplicate targets, unknown references or an empty replacement. | Publish nothing and leave the prior version intact. |
| Mix a supported change and a conflict with unrelated malformed and oversized Markdown. | Publish the supported change within budget. Ask only about the conflict. |
| Edit a nested Secondary after forgetting. | Reject old Rio results. Allow fresh authorized lookup of the independent edit. |
| Push externally after an offline withdrawal. | Preserve the external commit, suppress stale results and read the change after sync. |
| Delay a result, forget a passage and restart before sync. | Reject stale work. Read and manage unrelated notes in the same store. Accept fresh eligible evidence later. |

### Model behavior evaluation

Check whether a model keeps tentative plans tentative, preserves unrelated
edits when consolidating notes and asks only about material uncertainty.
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
