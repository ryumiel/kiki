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
connected client or model cannot grant itself additional access. Treat ordinary lookup text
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
For ordinary lookup, refresh plain files on access and Git commits at the
start of each turn. [Activity Instructions](#activity-instructions) have their own lifetime.
Reading never copies anything to Primary or authorizes a write.

Settings supply preferences. Only a current, qualified observation from the
responsible Module can answer a live state question. Rio can cite a manual
as reference material while reporting that current state is unknown.

## Activity Instructions

An Instruction is Git Markdown that Rio loads for a specific Activity and
model role. Apply the [request boundaries](../arch/rio-boundary.md#activity-instruction-ownership)
to every call. Run this decision table for both General and Training,
assuming all ordinary source, Activity and path permissions are valid.

| Operator allows this Secondary for Instructions | Authorized Activity designates source ID, repository-relative Markdown path and role | Expected start and model input |
| --- | --- | --- |
| No | No | Start normally without Markdown guidance. |
| Yes | No | Start unchanged. No automatic document selection. |
| No | Yes | Refuse this scope. The attempt leaves ordinary lookup unchanged. |
| Yes | Yes | Validate the full set before starting. Supply each document only to its designated roles. |

Registration and ordinary read access confer no Instruction permission.
Designation selects a document within the permitted paths and leaves
registration and synchronization coverage unchanged.
Exclude Primary and Feedback even after a user or Supporting Task edits
them. A Secondary alias of the same Primary repository and registered
branch cannot qualify its documents. Test identical paths and contents in
Primary, an undesignated Secondary and a designated Secondary. Only the
last can supply the designated role. Names, folders, embedded commands,
links and model choices cannot select documents or expand their roles.

### Ordinary lookup and role isolation

A valid designation excludes the **source ID and repository-relative path**
from ordinary lookup across Activities, even before loading or while the role
is inactive. Check this pair when selecting candidates and again before
reading, citing, delivering or restoring history. Exclude all versions and
excerpts for that pair. Only the authorized role loader may use it.
Withdrawing Instruction permission alone keeps the exclusion while a
designation remains. Git owners retain direct access.

A separate registration of the same file follows its own ordinary grants.
Rio does not trace the file across IDs to extend the exclusion. A fresh
lookup there can return reference data but cannot confer Instruction
authority or reuse a handle from the designated source. Operators who want
a rubric kept private should avoid granting ordinary access to it elsewhere.
No separate publication setting or private repository is required.

The current registry also accepts overlapping directory roots. Under the
[whole-repository policy](https://github.com/ryumiel/kiki/issues/1248),
only Git roots qualify for registration. Selecting a document within a
repository never creates a partial registration.

| Exercise | Expected result |
| --- | --- |
| Find lessons/rubric.md under source A, then designate that path in A for the evaluator | No ordinary search hit, direct read, citation or history reuse in A, including excerpts and earlier results. Repeat after narrowing access. Undesignated notes in A remain ordinary references. |
| Register the same material under ID B and leave it undesignated there | A fresh search in B can find and cite the rubric with read permission. Deny it without permission. A's old handle never works in B. |
| With current directory support, register the overlapping lessons folder as another source | Reading rubric.md follows that directory's grants. The designation in A neither blocks that read nor gives the result a role. |
| Designate one guide for instructor and evaluator, then remove one role | Both receive it initially. Only the remaining role receives it afterward. Ordinary lookup stays blocked. |
| Remove the last designation | Immediately use current ordinary grants and the current baseline commit. No historical exclusion or release approval. |
| Replace rubric.md with a designation for rubric-v2.md | No rename tracking. The new path requires explicit designation. A retained old file becomes readable under ordinary grants. To withhold it, delete it and advance the baseline to include the deletion. |

### Loading and replacing Instructions

Each Activity declares when to load and replace its required set. At entry,
read one latest authorized baseline commit per source for the whole set.
Use the existing Git baseline without another branch probe or remote call.
Pin Training materials, guidance and grading criteria together. Preserve
each request's snapshot through follow-up calls even if sync completes.

| Activity | Load or replace | Keep current set | End on required grant withdrawal or source disablement |
| --- | --- | --- | --- |
| General | New Conversation | Next turn or voice device handoff | That Conversation |
| DCS | New DCS Activity | Conversation renewal or reconnect | That Activity |
| Training | New lesson | Retry, grading or playback resumption | That lesson |

Verify the following cases in all three scopes. Inspect model requests,
pending deliveries and scope state. Leave unrelated scopes available.

| Change | Expected result |
| --- | --- |
| All required documents load | Start with the complete set. For each role, check the proposed default of declaration order and one copy per identical source, path and role. |
| One of two is missing, unreadable, unauthorized or over budget | Zero starts, partial sends or automatic substitutions, including older versions. Explain the cause without private text. Another Activity can start. |
| External edit without a baseline advance, or failed sync leaving A current | Continue using A while readable and authorized. |
| Explicit sync advances A to B after a document edit or unrelated commit | Zero reapprovals for the same Activity, source, repository, branch, path and role. Recheck grants and readability. Next turn finds ordinary notes at B and uses Instructions at A. Neither Instruction version appears in ordinary lookup under the designated ID. At replacement use B, or C if already current. |
| Replace repository or registered branch under the same ID, move the file or change role | Zero uses of the new target before explicit redesignation. Never infer a match from similar text. |
| Sync deletes a requirement at B | Continue with readable, authorized A. Refuse the next entry if B still lacks the document. |
| Revoke access or Instruction use for one requirement just before send, or disable its source | End the indicated scope immediately regardless of the pending task. Cancel pending sends and report why. Sync cannot restore permission. Revalidate everything on fresh entry after restoration. |
| Replace a source or lose read access to the pinned commit | Immediately stop reuse and pending sends. Never silently switch commits. |
| End or switch Activities | Discard the outgoing scope's Instructions. The incoming request uses only its own validated set. |

For General, check that a designated response guide changes only the
intended role's model input. For Training, give the evaluator a private
rubric with a unique test phrase and no other readable registration.
Check that the evaluator receives the pinned rubric. Keep its text and
private criteria out of instructor requests, public answers and restored
conversation history. Repeat during
sync and after revocation. Late grading results and playback acknowledgments
cannot advance an ended lesson.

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

Use a dedicated, ordinary Git checkout for a writable Primary. Rio alone
edits it on the configured branch. Users and external agents work in
separate clones or worktrees and integrate their changes through Git.
The branch name is the operator's choice. A remote is optional. Local
commits supply the next turn without restarting or fetching. The working tree, other branches, old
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
Keep superseded content unavailable through interruption and restart.
While recovery is pending, withhold the affected lines, including adjacent
prose on those lines. Keep unrelated results available. Fresh independent
evidence can qualify again. Forgetting preserves history and creates no
permanent content blacklist.

Serialize local changes with withdrawal and recovery. Construct the proposed
commit from the pinned tree and advance only a clean checked-out branch
at the same base. Verify the exact committed effect before retiring a
withdrawal. Reconcile interrupted work against local history under current
permissions. Never retry an expired automatic proposal. Preserve old remote
journal entries without dispatching them at startup. A previously confirmed
withdrawal still requires the matching commit in local history.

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

Require an enabled Read Write Primary with an explicit local branch. A Secondary never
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
Only forgetting the last content removes the document. Update the dedicated index and working tree together with the branch.

Before generation, bind the admitted operation and utterance to one job for
the explicit change purpose. Bind its proposal ID to that job, registration,
repository, branch, observed base, withdrawal generation, request
evidence, path and change digest. Reusing the job with changed input fails.
Use the same checked publication path for maintenance proposals.

A successful local update returns `committed_local`. A held change must
not be described as saved. Uncertain local completion or a pending
withdrawal requires checking recovery state before proceeding.

### Explicit Git synchronization

Only a current, explicit General request can select `memory_sync`. Offer
it on the first response with a writable Primary. Activity, prior context,
documents, automatic jobs and tool continuations cannot authorize sync.
The model chooses only the action. Rio resolves one matching fetch and
push destination from `origin` and uses the registered branch. Sync covers
the full committed branch history, including deletions.

| Request | Allowed result |
| --- | --- |
| Push | Publish the local tip by ordinary non-forced push. Never pull. |
| Pull | Advance the local checkout only to a verified remote descendant. Never push. |
| Sync | Push when ahead, pull when behind, do nothing when equal. |

Divergence requires manual integration in the user's workspace followed
by another explicit request. Never force, rebase, create a merge commit
or resolve conflicts. A dirty index or checkout, unfinished Git operation,
wrong branch or stale authority prevents unsafe updates. Network failures
leave local commits available. Report the actual result and never infer
success from a model response. Pull changes enter recall next turn.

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
explicit changes. Only a later turn uses the updated local commit.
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
rules above. Recall local changes on the next turn.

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
update against its original local commit.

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
| Correct, forget and search offline in one running conversation. | Both local commits succeed. The final search omits the forgotten passage. The remote remains unchanged. |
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
| Push externally after an offline withdrawal. | Report divergence on explicit sync and preserve both histories. |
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
