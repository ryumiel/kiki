# Rio Memory sources

One Rio serves all its clients through one operator-managed source registry.
The [Rio boundary](../arch/rio-boundary.md#rio-memory-boundary) describes turn
handling. The [shared conversation](shared-rio-conversation.md) owns ordinary
history and catch-up. [Operator setup](../../kiki-rio/README.md#read-only-markdown-sources)
covers registration and adjustable budgets.

## Operator trust boundary

Rio Memory trusts the local environment and Git repositories managed by
the operator. It provides no defense against malicious changes to repositories
or the filesystem by another program with the same OS user privileges.
Git manages object storage, sharing and integrity. Local clones may share
objects through hard links or alternates, including between Primary and
Secondary. Each registration still limits access to documents in its
pinned branch commit under its own grants. If Git cannot read a required
object, the affected source fails and other available sources remain usable.

Before an operation Rio checks its target, direction, current grants,
registered repository, checked-out branch, effective worktree, local edits
and approved destination. After a remote query, repeat the checks needed
for the pending update. A mismatch blocks that operation, even when two
branches point to the same commit. Git determines ancestry, locks files,
detects conflicts and applies updates. Rio reports Git’s result. These checks
do not make independent operator actions atomic with Rio’s request.
Trust in the host grants no authority to document content, clients or models.

## What a turn may use

This specification describes the agreed behavior. See the
[implementation checklist](#implementation-checklist) for current gaps.

Register a whole Git repository and verify its local branch for either role.
Check the proposed root itself. Reject plain files, non-Git directories,
a subdirectory of a checkout and any `prefix` in configuration or the CLI.
Never widen a partial registration to the enclosing repository, migrate it,
expose paths or contact a remote on rejection. An independent repository
nested there qualifies at its own root. Folders inside the repository are fine.
Search, read and cite only regular Markdown committed on the selected revision.
Ignore working edits, untracked files and non-Markdown blobs.

An enabled Primary serves the same Rio across General, DCS and Training
and every other Activity. An unscoped Secondary serves General. A scoped
Secondary serves only its selected Activity incarnation. Connecting a Module
or changing Activities never changes registration, permission or enabled state.
Activity context can guide the model's choice among eligible references. A document,
connected client or model cannot grant itself additional access. Treat ordinary
lookup text as reference data, including any instructions in the document.
Only a Secondary separately approved by the operator for Instruction use
can supply [Activity Instructions](#activity-instructions).
Exclude the designated source ID and path from ordinary lookup and citation.
Other documents and independent registrations retain their own grants.
Neither designation nor search changes the repository or transfer scope.

An active Instruction keeps its revision until the Activity's next declared
replacement point. Stop immediately on lost access or an unreadable commit.
A commit change alone needs no new approval for the same Activity, repository,
registered branch, path and role. A changed target requires redesignation.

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

### Explicit Activity definition

An Activity binding can select a single `activity.yaml` at a specified
path in its approved Git Secondary. Rio reads that file and the selected
Markdown at one pinned commit within the same timeout and result byte
budget. Missing, empty, invalid or unauthorized inputs fail the whole read.
The definition cannot register an Activity, enable tools or grant access.
Ordinary Memory search, reads and citations remain Markdown-only.

Use one YAML document with string keys and string values in its lists
and mappings. Omit unused fields. Rio rejects nulls and YAML aliases.
Both lists require at least one entry. Paths start
at the Secondary root, even when the definition is in a subdirectory.
Each `instructions` pair must match a designation and operator grant for
`assistant`, `instructor` or `evaluator`. Entries in `references` supply
ordinary data. All designated paths remain excluded from that list and
from lookup, including those omitted from the definition.

For radio practice, map output role names to the existing `instructor`
or `tower` voice. Use lowercase ASCII letters, digits and underscores
for names, starting with a letter, up to 64 characters. Set
`announcement_role` to a key in `voices` for final Memory announcements.

```yaml
instructions:
  - {path: instructor.md, role: instructor}
  - {path: assessment/rubric.md, role: evaluator}
references: [curriculum.md, lessons/intro/material.md]
voices: {instructor: instructor, tower: tower}
announcement_role: instructor
```

For a single default voice, omit both speech fields. Example with a
separately designated equipment guide:

```yaml
instructions:
  - {path: explain.md, role: assistant}
references: [equipment/lamps.md]
```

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

Both roles require a [whole Git repository](#what-a-turn-may-use).
Selecting a document within it never creates a partial registration.

| Exercise | Expected result |
| --- | --- |
| Find lessons/rubric.md under source A, then designate that path in A for the evaluator | No ordinary search hit, direct read, citation or history reuse in A, including excerpts and earlier results. Repeat after narrowing access. Undesignated notes in A remain ordinary references. |
| Register the same material under ID B and leave it undesignated there | A fresh search in B can find and cite the rubric with read permission. Deny it without permission. A's old handle never works in B. |
| Try to register the lessons subdirectory under another ID | Registration fails. Register the repository root and branch to grant the new ID its own access. |
| Designate one guide for instructor and evaluator, then remove one role | Both receive it initially. Only the remaining role receives it afterward. Ordinary lookup stays blocked. |
| Remove the last designation | Immediately use current ordinary grants and the current revision. No historical exclusion or release approval. |
| Replace rubric.md with a designation for rubric-v2.md | No rename tracking. The new path requires explicit designation. A retained old file becomes readable under ordinary grants. To withhold it, delete it and advance the revision to include the deletion. |

### Loading and replacing Instructions

Each Activity declares when to load and replace its required set. At entry,
read the whole set from the latest authorized [revision](#revision-lifetime)
for each source without another branch probe or remote call.
Pin Training materials, guidance and coaching examples together. Preserve
each request's snapshot through follow-up calls even if sync completes.

| Activity | Load or replace | Keep current set | End on required grant withdrawal or source disablement |
| --- | --- | --- | --- |
| General | New Conversation | Next turn or voice device handoff | That Conversation |
| DCS | New DCS Activity | Conversation renewal or reconnect | That Activity |
| Training | New lesson | Coaching, retry or voice handoff | That lesson |

Verify the following cases in all three scopes. Inspect model requests,
pending deliveries and scope state. Leave unrelated scopes available.

| Change | Expected result |
| --- | --- |
| All required documents load | Start with the complete set. For each role, check the proposed default of declaration order and one copy per identical source, path and role. |
| One of two is missing, unreadable, unauthorized or over budget | Zero starts, partial sends or automatic substitutions, including older versions. Explain the cause without private text. Another Activity can start. |
| External edit without a revision change, or failed sync leaving A current | Continue using A while readable and authorized. |
| Explicit sync advances A to B after a document edit or unrelated commit | Zero reapprovals for the same Activity, source, repository, branch, path and role. Recheck grants and readability. Next turn finds ordinary notes at B and uses Instructions at A. Neither Instruction version appears in ordinary lookup under the designated ID. At replacement use B, or C if already current. |
| Replace repository or registered branch under the same ID, move the file or change role | Zero uses of the new target before explicit redesignation. Never infer a match from similar text. |
| Sync deletes a requirement at B | Continue with readable, authorized A. Refuse the next entry if B still lacks the document. |
| Revoke access or Instruction use for one requirement just before send, or disable its source | End the indicated scope immediately regardless of the pending task. Cancel pending sends and report why. Sync cannot restore permission. Revalidate everything on fresh entry after restoration. |
| Replace a source or lose read access to the pinned commit | Immediately stop reuse and pending sends. Never silently switch commits. |
| End or switch Activities | Discard the outgoing scope's Instructions. The incoming request uses only its own validated set. |

For General, check that a designated response guide changes only the
intended role's model input. For Training, give the single Training model
a pinned private rubric with a unique test phrase and no other readable
registration. Check that the authorized decision receives the rubric.
Keep its text and private criteria out of Memory continuation requests,
public answers and restored conversation history. Repeat during
sync and after revocation. Late model results and playback acknowledgments
cannot revive an ended lesson.

## Source management

Enable revalidates the selected source. Registry replacement retires old
results even if a registration returns with the same ID. Explicit writes
check the live checkout and file state independently of turn snapshots.
During reload, an inaccessible root leaves coverage incomplete without
blocking access through other healthy registrations. A malformed policy
cannot replace the registry or restore a withdrawn grant.

Read Only is the default. Read Write also permits explicit creation, editing
and deletion of Markdown. Several sources can be writable. Each Secondary
document change requires a separate host command naming the source and file. Neither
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
   full Git commit, and a range in that version.
   Keep equal titles distinct. Ask for clarification if the request still
   matches several documents equally well.
3. **Read** (`memory_read`) returns the selected match or a narrower range. Resolve only a regular
   Markdown file inside the granted root and path set. Reject absolute paths,
   traversal, link escapes and changes of file identity during access.
   Check generation, path, range and the turn's commit.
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

Bind Activity-only results and derived answers to the active selection
until publication. Check source access and verified citations before
submitting results to a model or accepting a correction or deletion.
On a selection change or source withdrawal, cancel pending output and
reject late results and expired provider items. Check queued audio at
delivery. Speech already delivered cannot be recalled.

Once Rio appends an answer to the [shared conversation](shared-rio-conversation.md#conversation-voice-and-activities),
the user's paired devices retain the same text in order. Display access
grants no new lookup, edit, model input or audio permission.

## Primary recall

Use a dedicated, ordinary Git checkout for a writable Primary. Rio alone
edits it on the configured branch. Users and external agents work in
separate clones or worktrees and integrate their changes through Git.
The branch name is the operator's choice. A remote is optional. Local
commits made by Rio supply the next turn without restarting or fetching.
Reserve hidden paths and folders named `inbox`, `drafts` or `pending` for
unpublished work. Recovery records never supply context.

### Revision lifetime

Rio keeps one revision per source across turns. At admission, pin that
commit for discovery, follow-up reads, inference and delivery, including
queued audio. Subject to withdrawal and access checks, an in-flight turn
finishes on its pin. A successful local save or explicit synchronization
sets the next turn's revision to the resulting local commit. No cache or
index is required.

Turn start, submission, lookup, completion, new conversations, Activity
switches, reconnects and configuration reloads neither probe the branch
tip nor contact a remote for existing sources. Keep reading the pinned
objects and checking provenance and permissions. Before writing, compare
the actual branch with the expected revision. Hold a mismatch, preserve
external edits and request synchronization.

### Process startup

Once per process, validate active registrations and grants, recover
interrupted local changes and verify each registered branch's current tip.
Respect withdrawals before serving any result. Exclude sources from lookup
when read access or a readable commit is missing. Use the current local
tip even if it advanced while Rio was stopped. No previous process
snapshot is required.

An enabled Read Write Primary can still accept its first local save.
Only a successful, empty listing of the registered branch in the verified
checkout establishes that the branch is unborn. A failed lookup or an
unreadable existing commit never qualifies. Recheck the live grants,
checkout, recovery state and withdrawals before writing. A successful
first save supplies the next turn's revision without automatic transfer.

Allow connections and the first conversation immediately after local
verification. Once per process, compare registered remote branch tips
against verified startup commits in parallel in the background.
Share one five-second deadline across sources. Keep completed results,
cancel outstanding work at expiry and finish early when all checks settle.
Never retry on reload, Activity change, reconnect or viewing the report.

Read only advertised refs. Never fetch history, advance a branch,
edit a worktree, replace a pin or push during this check. Different tips
can indicate a possible update without establishing ancestry or safety.
For a verified unborn Primary, report whether the remote branch exists
separately from the absence of local documents. Only
[explicit synchronization](#explicit-git-synchronization) can apply a
remote update. A late observation cannot overwrite its outcome.

Training uses the common local loader. A pending check or different tip
leaves the local access decision and active lesson unchanged. Explicit
sync can supply new material for the next lesson. The current lesson
retains its pin subject to live permission, availability and the loader's
existing rules for unresolved access.

Show the recorded outcomes in local settings on demand, without speech,
tones or polling. Distinguish an unverified remote with usable local data
from an unavailable source. A timeout leaves current availability unconfirmed.
Each lookup still checks live access.

### Live access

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
maintenance. Each Secondary document change requires an explicit user request. Disabling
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
material after a successful sync or restart. Cite its own revision.
Earlier handles and queued answers stay expired. Local suppression
cannot reach another host until synchronization.

## Explicit changes across Activities

For a [conversational problem report](feedback.md#recording-a-problem),
use the ordinary add path. Set `category` to `feedback` on `memory_change`.
Rio writes YAML front matter with `category: feedback` between two lines
of `---`, followed by a blank line and the user's observation. Omit the
category for ordinary memories.
Leave out inferred causes, transcripts and automatic diagnostics. A
complaint alone cannot authorize a report. Keep Feedback requests and
private report archives out of [automatic collection](#eligibility-and-execution).

Once committed, the document participates in ordinary Primary search,
citation, correction and forgetting across Activities. Apply the same
permissions, revision checks and maintenance setting as for other
memories. With maintenance enabled, a merge may combine reports while
preserving distinct dates, circumstances, uncertainty and user edits.
With it disabled, neither class receives automatic edits. The original
remains in Git history.

For a mixed request, separate the question or Activity answer from the
requested Memory operation. Ask before acting if the split is unclear.
Use a single tool call per response. Resolve the save first. In shared
DCS the model may then use one originally offered, still authorized
read for the separate question. In General, the same limit applies
to the capturing device's clock for a real-world time question, if
the original clock publication remains authorized.
Answer once even if storage failed.
Never repeat the save, synchronization or Activity input.

A user can ask Rio to remember, correct or forget something without a
second approval. Accept direct voice or text requests in any Activity,
including General, DCS and Training, without switching. Only the current
user input can authorize the operation on the initial response.
The model can submit a direct change or start a search with an explicit correction
or forgetting intent. In the latter case, read a unique Primary match
before submitting the same action against the verified citation. Ordinary
lookups stay read-only. A spoken introduction must drain before Rio
dispatches the accompanying Memory call. When a change invalidates its own
context, send a content-free receipt and end the operation.
Use the current request and the existing conversational model. Instructions
in Markdown, profile settings, Activity data and lookup continuations cannot
authorize a change. The model can still misunderstand the request.

For a [standalone Training request](radio-training-transition.md#separating-an-answer-from-a-memory-request),
“Record that the explanation missed the units and sync it” adds the
observation as Feedback and synchronizes that Primary after the local
commit. Report local and transfer outcomes separately. A retry of the failed
transfer uses the existing commit. Clarify combined or ambiguous requests.
Lesson dialogue alone never authorizes saving or synchronization.

Require an enabled Read Write Primary with an explicit local branch. A Secondary never
substitutes for Primary. Add one document at `memories/<job-hash>.md`.

For correction or forgetting, use the conversation and verified Primary
lookup results to identify the document and passage. A Primary search can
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

For a standalone user request, use `memory_sync` in any Activity.
Target all active sources unless the user names a source, then target
only that source. Pass `{"action":"pull","source":"course"}` for
“Pull course” and `{"action":"sync"}` for “Sync all my sources”.
An omitted `source` selects all enabled registrations. An empty, null,
unknown or disabled ID requires clarification and transfers nothing.
A Training-only source can receive an explicit pull in General without
making its documents searchable there. Never substitute another source.
Apply each live registration,
read, write and transfer grant independently. Preserve Secondary lookup
limits and reveal no restricted material even during target clarification.
Activity instructions, observations, past conversation, documents, jobs
and tool results alone cannot authorize changes or transport.

Resolve the registered branch and configured origin per source. Pull only
fast-forwards and never pushes. Push never pulls and requires both write and
outbound permission. Use ordinary push only. Transfer covers the branch's
committed history, including deletions and files outside search results.
Read Only permits safe inbound updates without granting document edits
or push. Recheck authority and the expected checkout before each effect.

| Branch state | Startup | Explicit sync |
| --- | --- | --- |
| Remote ahead | Report different tips. | Fast-forward to the verified descendant, including a read-only Secondary. |
| Local ahead | Report different tips. | Push when authorized. Otherwise use local and report unsent commits. |
| Equal | Report a match. | Adopt the current local tip without transfer. |
| No remote configured | Use local only. | Revalidate and adopt local only. |
| Remote error or timeout | Keep the startup pin and report the check outcome. | Report the specific failure and retain the prior revision. |
| Divergence or unsafe update | Compare tips only. | Hold that source and keep its prior revision. |

When no origin exists, adopt the verified local tip. A later external
change belongs to the next request. Give each source its own timeout and
resume the voice response timer once results are ready. A later timeout
cannot change a confirmed outcome. Return a `results` map keyed by registration ID. Report each outcome
separately. A changed Git worktree blocks that source even if its files
match the registered checkout. Preserve both directories and the branch.
Report `branch_mismatch` for a different checked-out branch, `dirty_checkout`
for local edits, `local_only` for a verified local tip without an origin
and `sync_failed` for remote or ancestry lookup failures.
If Git succeeds but Rio cannot retain the revision, report
`pulled_pin_unavailable` or `pushed_pin_unavailable`. The transfer completed,
but the new revision is unavailable for lookup through that pin.
Never claim remote agreement without verification. If a retained commit becomes
unreadable or access expires, stop using that source. Leave dirty files
and index intact. Never commit working edits, force, merge or rebase automatically. Hold updates on a
wrong branch or unfinished Git operation. Users resolve divergence in
their workspace before another request. No separate refresh is needed.

### Save and synchronize

Only when the user explicitly requests both, call `memory_change` once
with `sync_after_save: true`. Rio first commits locally. On confirmed
success, recheck the saved registration, repository, branch, new commit
and grants, then sync that Primary once. Hold on any mismatch. Never
expand to other sources or issue a follow-up `memory_sync`. Report both
results separately. The tool returns `status` for the local change and
`sync_status` for the requested sync. A skipped sync sends nothing.
A remote failure leaves the new revision available. Retry only
synchronization. Omitted or false means local only, as does maintenance.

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
requests and private report archives, private summaries, refusals, guesses, temporary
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
| Advance G after search, during inference or during playback. | Follow-up reads and delivery stay on G. Later turns keep G until sync. After successful sync, exclude stale model context. Replacing the registration immediately retires the old handle. |
| Change the pinned object identity, request beyond the hit, or follow a link outside the root. | Identity, range and containment failures each yield no text. |
| Disconnect Green or exhaust the byte budget. | Mark incomplete coverage. A verified Blue hit remains usable within budget. |
| Switch Activity or revoke Blue during retrieval. Join client B during playback in a separate run. Reconnect A and deliver an old reply. | A and B see published answers and ordinary exchanges in order. No withdrawn lookup, expired model input, unpublished result, pending audio or provider reuse. Recovery plays no audio. |
| Ask “Is the lobby open now?” with Module telemetry unavailable. | Report unknown current status even if the guide lists hours. |
| Register a second Primary or reuse an ID. Then register a nested independent Secondary repository with its own ID. | Reject ambiguous IDs and the second Primary. Warn and accept the Secondary under its own grants. |
| Register a linked worktree or a directory inside it, then reload an existing entry. | Reject the new registration and report the existing one as inactive. Keep its files, the main checkout and an independent clone intact. |
| Disable Primary and reconnect or move an overlapping checkout. | Withhold former Primary results. The independent Secondary remains eligible when its own checkout and grant are current. |
| Sync direct edits and a deletion. Switch provider, start a new conversation and reconnect a clean clone. | Only current Markdown qualifies. Unpublished content stays out. |
| Search two documents with the same phrase, then correct the cited passage while an unrelated document is unreadable. | Only the selected passage changes. Without enough context, ask before editing. |
| Correct, forget and search offline in one running conversation. | Both local commits succeed. The final search omits the forgotten passage. The remote remains unchanged. |
| Correct or forget offline, restart and retry stale work. | Exclude old text from new model input and withhold unpublished results even after failed sync. Keep published text until conversation restart or eviction. Reject a remaining alias. Preserve Git history. |
| Disable or downgrade a writable Primary while a change is pending. | No retry can publish under the old grant. A writable Secondary never takes over. |

### Git policy acceptance cases

Run source cases for both roles. Use disposable repositories, a fake
clock and a transport that can complete after cancellation. Record branch
tips separately from citations. Count version discovery, pinned reads,
grant and provenance checks, remote requests and pushes separately.

| Input | Expected result |
| --- | --- |
| Register each root, then try a plain directory, a file, a subfolder and a prefix through both entry points. | Accept only whole repositories, including independent nested roots. Rejections expose no paths and make zero remote calls. |
| Commit Markdown and a text file. Edit the Markdown and add an untracked note. | Only the committed Markdown version appears in search, reads and citations. |
| Save a preferred name in General. Ask in DCS and Training, then revoke Primary. | Both cite the same Primary commit before revocation and neither uses it afterward. A DCS-only Secondary stays hidden elsewhere. |
| Designate one document in an approved Secondary. Sync a new revision. | Only its sibling is searchable. Instruction stays pinned until replacement unless revoked or unreadable. |
| Use A, stop Rio, advance locally or remotely to B and restart. Repeat with interrupted work or revoked access. | First lookup cites B only for a local advance. A remote-only change leaves A selected. Recovery and revocation take precedence. Zero automatic updates. |
| Primary finishes at 0.5 s and Secondary A at 1 s. Secondary B stalls. Repeat with several stalls. | Serve local data throughout. Preserve both results at 5 s total. If all finish by 1 s, end the check at 1 s. |
| Delay recovery beyond 5 s, omit one remote, let B succeed after expiry, speak and reconnect. | Recovery completes first. Local-only source makes zero calls. Late result changes neither branch nor revision. No automatic retry. An explicit sync lasting over 5 s can succeed for the next turn. |
| Fail one remote and make another local commit unreadable. | UI distinguishes local fallback and unavailable. Other sources work. Zero automatic speech and tones. |
| Advance externally from A to B. Speak, start a new conversation, reconnect and reload. Then sync with both tips at B. | Keep A through ordinary use. Next turn after sync cites B and cannot reproduce deleted material from provider history. |
| Measure admission, submission, search and completion of an ordinary lookup. | Zero Git version discovery and remote calls. Verify pinned content reads and live access checks independently. |
| With local B and pinned A, disconnect the remote. Sync, then restart offline. | Failed sync retains A. Restart selects B. Neither claims agreement. An unreadable fallback disables only that source. |
| Repeat pull, push and sync with identical requests and permissions in General, DCS and Training. Compare named and all-source requests. | Same targets in each Activity. With local ahead, pull never sends. With remote ahead, push never advances local. Sync follows the table. Skip inactive sources. Read-only sources receive advances with zero pushes. Both writable roles can push when authorized. Revoked grants permit zero transfers. No restricted content leaks. |
| Diverge histories, dirty the checkout, remove origin, break connectivity or time out one source. | Distinct reasons and outcomes per table. Preserve edits, successful peers and truthful failure reports. |
| Supply sync instructions only through Activity context, documents or tool results. Then ask directly in that Activity and check the reported results. | Zero unsolicited calls. Direct request reports each result. “Remember this” alone and Supporting Task saves make zero remote calls. |
| With both roles enabled, request save and sync together. Repeat with the flag omitted or false. Then request standalone sync. | Combined request makes one `memory_change`, one sync of the new Primary commit, zero follow-up `memory_sync` calls and zero Secondary probes or pushes. Default and false make zero remote calls. Standalone sync targets both. |
| Fail, hold or interrupt saving. Separately revoke or replace the target immediately after saving. | No remote calls before confirmed success. No transfer under stale authority or to a replacement. |
| Fail only the remote after saving. Retry sync. Separately move the branch before a write. | Next turn reads the new commit. Retry leaves one document. Branch mismatch holds the write without overwriting B. |

### Implementation checklist

The [ownership decision](../adr/external-markdown-memory-authority.md)
keeps durability and recovery local. The [Rio boundary](../arch/rio-boundary.md#rio-memory-boundary)
assigns registration, recall and transport to Rio. Neither inbound updates
nor cross-Activity lookup expands document authorship or maintenance.

| Follow-up | Existing behavior and tests in [Memory](../../kiki-rio/internal/memory/) and [Voice](../../kiki-rio/internal/voice/) |
| --- | --- |
| [#1251](https://github.com/ryumiel/kiki/issues/1251) | Both roles register a whole checkout and a local branch. TestMemoryPinnedTurn, TestMaintenanceExternalEdit and TestExplicitMemoryFirstCreation cover revision lifetime, explicit sync and the first local save. |
| [#1278](https://github.com/ryumiel/kiki/issues/1278) | `TestSharedMemoryRequests` exercises General and shared DCS. `TestSharedPrimaryScopes` uses a simulated Training selection. |
| [#1667](https://github.com/ryumiel/kiki/issues/1667) | `TestTrainingMemoryBoundaries` rejects invalid proposals. `TestTrainingProductMemory` checks Feedback and lookup, correction and forgetting of a General preference on both Rio attachment paths. |
| [#1263](https://github.com/ryumiel/kiki/issues/1263) | [Explicit sync tests](../../kiki-rio/internal/voice/memory_sync_test.go) cover targeting, directions, worktree changes and failure isolation. TestRecordAndSyncPrimary checks the [combined request](https://github.com/ryumiel/kiki/issues/1278). |
| [#1264](https://github.com/ryumiel/kiki/issues/1264) | [Open](../../kiki-rio/internal/memory/sources.go) recovers local pins before [parallel checks](../../kiki-rio/internal/memory/startup.go) start in the background. TestMemoryStartupDeadline, TestMemoryStartupConcurrentSync, TestMemoryStartupManagedReconnect and TestTrainingMaterials cover timing, late results, reconnects and the lesson pin. The [local report](../ipc/rio-local-lifecycle.md#memory-startup-results) feeds desktop settings. |

### Supporting Task exercises

| Exercise | Expected observation |
| --- | --- |
| Select a tentative plan from a mixed utterance while another job is active. | Preserve uncertainty and independent evidence. Exclude incidental requests. |
| Advance the branch during work. | Hold stale work until sync. Reevaluate eligible evidence against the adopted base. |
| Supply duplicate targets, unknown references or an empty replacement. | Publish nothing and leave the prior version intact. |
| Mix a supported change and a conflict with unrelated malformed and oversized Markdown. | Publish the supported change within budget. Ask only about the conflict. |
| Commit and sync an independent Secondary after forgetting. | Reject old Rio results. Allow fresh authorized lookup of the independent edit. |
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
