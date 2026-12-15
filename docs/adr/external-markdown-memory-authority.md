# External Markdown Memory Authority

## Context

Kiki needs to incorporate relevant external memory edits into later interactions.
A private task can return a proposal, and the resource owner decides whether
to apply it. [The Rio boundary](../arch/rio-boundary.md) describes Rio's runtime
responsibilities. [The comparison issue](https://github.com/ryumiel/kiki/issues/1059)
covers storage and reconciliation before runtime integration.

## Decision

The configured local branch in Rio's dedicated Git clone owns durable
Primary memory. Read Markdown from a pinned commit. The worker proposes
changes with source evidence, a stable candidate ID and the observed base.
The publisher checks that base and records the candidate binding in the
local commit. Reconcile interrupted changes against local history.

Register whole Git repositories for both Primary and Secondary. Each
registered local branch supplies committed Markdown at a revision Rio
retains across turns. Primary recall follows the user across Activities
on that Rio. Secondary retains its configured scope.

Remote synchronization is optional. At process startup Rio may check
configured remotes and safely fast-forward even a read-only source.
Only an explicit current user request permits subsequent synchronization
or any push. Publishing requires write and transfer grants. Users edit
in a separate checkout and resolve divergence there. See
[Git synchronization](../specs/rio-memory-sources.md#explicit-git-synchronization).

Registering an enabled Read Write Git Primary gives Rio a standing grant
to maintain it under the [Supporting Task policy](../specs/rio-memory-sources.md#supporting-tasks).
The operator can revoke that grant independently of explicit edits.
A writable Secondary still requires an explicit request. The publisher
checks the live grant for every proposed change.

Human edits integrated into the local branch have the same authority as
Rio's commits. Reconsider stale proposals against the new revision.
Corrections supersede earlier text while retaining Git history.

At the [conversation switch](../specs/feedback.md#recording-transition),
an explicit request to record a problem gives Primary ownership of the
observation. Rio's publisher reconciles retries across device handoffs.
Ordinary recall, editing and maintenance grants apply to the saved entry.
Automatic collection cannot originate a report. Dedicated submissions
stay with the paired Outbox until that route closes.

## Rationale

Local commits make corrections and forgetting effective offline and visible
on the next turn. A dedicated checkout keeps Rio from competing with an
editor for the same index. Separating storage from synchronization leaves
the operator in control of when committed history reaches another host.

A whole repository makes the registration boundary match the branch
history that Git can transfer. Search still excludes non-Markdown files.
Bounded startup checks bring in work completed while Rio was stopped.
Retaining revisions keeps branch discovery and network delays out of
ordinary turns and makes repeated citations stable.

Keeping a report with other memories lets users correct an observation
where Rio will next read it. Git preserves earlier wording even when
maintenance combines related entries.

The original remote publication experiment used a [synthetic fixture](../../scripts/external-memory-reconciliation.test.mjs)
with one bare Git repository and separate human and worker checkouts. The
worker may propose and publish a replacement of one Markdown path. A local
receive hook checks the declared worker identity and file scope. The hook uses
commit metadata as a fixture stand-in for authenticated write access.

| Case | Observed outcome |
| --- | --- |
| Direct external edit | Fetch exposes the full new revision and edited text. The original snapshot remains readable. |
| User correction and lost acknowledgement | A write from the observed base preserves the existing dark-mode preference and corrects print size. A fresh clone finds the candidate ID and returns the original accepted revision after the success response is suppressed. Reuse of that ID with different input is rejected. |
| Same-base proposals and intervening write | The competing proposal is held. When a human commit lands after Git advertises the old ref, the receiver rejects the expected-head update. Re-reading leaves the unrelated human change intact. |
| Scope and reconnect | The receive hook rejects the worker's out-of-scope edit. When the remote is unavailable, the last snapshot remains readable and publication fails. After recovery, a fresh fetch returns the authoritative head and the retry still resolves to its original accepted revision. |

Reproduce from the repository root with the declared Node toolchain and Git.
The test prints the full commit IDs and candidate IDs for the run.

```text
node --test scripts/external-memory-reconciliation.test.mjs
```

For the Letta comparison, install `@letta-ai/letta-code@0.34.98` with npm in a
disposable directory outside Kiki. Set `KIKI_LETTA_CLI` to the absolute path of
its `dist/letta.js` entry point (under the installed package in
`node_modules`) and rerun the same command. The probe creates a disposable
agent and configuration, invokes the local memory commands, and makes zero
model calls. The comparison ran on Windows with Git 2.45.1 and Node 24.22.2.

## Rejected alternatives

**Refresh on every turn or read loose files.** Both let unrelated edits
change recall mid-conversation. Repeated branch discovery also delays
admission even when the user never asks for a document.

**Require remote acceptance for every edit.** This ties local recall to
network availability and leaves the checkout behind a successful push.
Automatic merging can also silently combine conflicting user intent.

**Approve every observation.** A prompt per item interrupts the conversation.
Reserve questions for meaningful uncertainty and let the operator stop
automation without giving up explicit corrections.

**Letta Code local MemFS as the first memory backend.** The pinned CLI created
agent-owned MemFS with its own Git history. After importing the same initial
Markdown bytes and configuring the external path as an additional remote, the
actual `memory pull` command returned `updated: false` with a local-storage
explanation. Fresh CLI processes exported the old bytes after the direct edit,
the user correction, and reconnect. The experiment gave Letta no authorized
publication path. A custom bridge would still need to import the accepted
snapshot, bind proposals to it, arbitrate conflicts, and reconcile candidate IDs
after lost acknowledgements.

The [pinned mirror command](https://github.com/letta-ai/letta-code/blob/17026e2fb2f4b04127477230577a0d5ad11e155d/src/cli/commands/memory-repository.ts)
adds a push destination for agent memory. [Letta shared memory](https://docs.letta.com/concepts/shared-memory)
uses a Letta Cloud repository. The local probe did not exercise native mirror
push, hosted shared memory, a model-generated proposal, hosted conflict
resolution, or session replay. A separately justified Letta proposal worker can
use the same read-only snapshot and result boundary. Production inference with
the local backend would still require a configured model provider.
[Letta self-hosting](https://docs.letta.com/self-hosting) describes the runtime
and provider requirements.

## Consequences

Conversational Feedback still uses the [Outbox](feedback-outbox-ownership.md).
Primary takes over those requests when Rio switches the conversation
route, independently of the later removal of the dedicated form.

Rio now requires a whole Git repository for both roles and retains
revisions across turns. Primary recall across Activities, startup pulls
and explicit per-source synchronization across Activities still await
[implementation](../specs/rio-memory-sources.md#implementation-checklist).

Operators who only want manual writes must opt out of maintenance. A model
can misinterpret intent, so edits remain inspectable and correctable in Git.

The operator supplies Git and a dedicated local clone. Only synchronization
needs a remote and any credentials it requires. Local commits can accumulate
while offline. If a push loses its reply, compare the two branch tips on
the next explicit request. Never infer remote acceptance from local success.

Typed preferences, the [private Markdown inspector](../getting-started.md#private-markdown-summaries)
and [feedback publication](../specs/feedback.md) use distinct grants and
data flows. A summary grants no write access. A local Outbox receipt
confirms local storage, while publication requires an accepted Git revision.

Broader reconciliation still needs rules for overlapping corrections, retry
bounds, restart custody and remote authorization. Local Git fixtures exercise
revision handling without qualifying hosted credentials or network outages.
