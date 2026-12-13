# External Markdown Memory Authority

## Context

Kiki needs to incorporate relevant external memory edits into later interactions.
A private task can return a proposal, and the resource owner decides whether
to apply it. [The Rio boundary](../arch/rio-boundary.md) describes Rio's runtime
responsibilities. [The comparison issue](https://github.com/ryumiel/kiki/issues/1059)
covers storage and reconciliation before runtime integration.

## Decision

Use a minimal Git adapter and a separate reconciliation worker for the initial
integration. A configured external repository and accepted branch own durable
memory. Read Markdown from a full accepted commit ID. The worker returns a
scoped proposal with the base revision, stable candidate ID, and source
evidence. A separate publisher validates the proposal and uses the expected
accepted head as a write condition. Record the candidate ID and its binding to
the proposed input in the same commit as the edit. Reconcile an uncertain push
against accepted history before publishing again.

Registering an enabled Read Write Git Primary gives Rio a standing grant
to maintain it under the [Supporting Task policy](../specs/rio-memory-sources.md#supporting-tasks).
The operator can revoke that grant independently of explicit edits.
A writable Secondary still requires an explicit request. The publisher
checks the live grant for every proposed change.

Human edits to the accepted branch have the same revision authority as accepted
worker edits. Hold stale proposals for reconsideration from the new revision.
Use an explicit correction to supersede the earlier text and retain the prior
revision in history. The first integration can hold all stale writes instead
of inferring a semantic merge from a clean textual merge.

## Rationale

The operator chooses a single destination for automatic changes. Keeping
that choice separate from lookup and session-private work lets Rio retain
useful observations across clients without giving every source write authority.

See [offline feedback](../specs/feedback.md) for the application of this decision to user reports.

The [synthetic fixture](../../scripts/external-memory-reconciliation.test.mjs)
uses one bare Git repository and separate human and worker checkouts. The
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

Operators who only want manual writes must opt out of maintenance. A model
can misinterpret intent, so edits remain inspectable and correctable in Git.

The Git path requires Git, scoped remote credentials, a checkout or equivalent
object store, and a small worker and publisher. It also owns freshness,
write arbitration and evidence. Retain the source event, input and accepted
revisions, candidate ID, policy disposition, and any unresolved push outcome.
Keep a last accepted snapshot available when refresh fails and surface its
age. A private result may become stale while Rio keeps processing the active
interaction. Refresh the relevant memory for a later interaction, and recheck
the operation and revision before applying any pending result.

Typed preferences, the [private Markdown inspector](../getting-started.md#private-markdown-summaries)
and [feedback publication](../specs/feedback.md) use distinct grants and
data flows. A summary grants no write access. A local feedback receipt
confirms local storage, while publication requires an accepted Git revision.

Broader reconciliation still needs rules for overlapping corrections, retry
bounds, restart custody and remote authorization. Local Git fixtures exercise
revision handling without qualifying hosted credentials or network outages.
