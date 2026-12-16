# Feedback

Conversational feedback goes to Primary. Frontend and Integration share a
separate Markdown Outbox for form submissions on the paired Rio.

## Recording transition

The first row describes the product today. Each later row takes effect
only when its implementation ships. Follow the input route even when
the same words could appear in a form or a conversation.

| Stage | Explicit voice or text request through a model | Dedicated Feedback UI | Submission without a model |
| --- | --- | --- | --- |
| Today, after the [conversation switch](https://github.com/ryumiel/kiki/issues/1278) | Save once to Primary as `feedback` | Direct form submissions and browsing stay on the Outbox | Only the connected form can submit to the Outbox |
| [Dedicated feature removal](https://github.com/ryumiel/kiki/issues/1280) | Same Primary route | No panel, form or dedicated text submission | No submission path |

Model-mediated text follows the conversation column even when entered
from a panel. Without a usable model, a conversation saves nothing.
Only a separate user action can submit a form while it exists. Never
offer both recording tools, mirror a save or redirect a failed request.

### Verification at each switch

For the conversation switch, test General and DCS voice and common text
input against the [explicit change rules](rio-memory-sources.md#explicit-changes-across-activities).
Check the form separately. Confirm these outcomes in that PR and repeat
the Primary cases in the removal PR with no Outbox files created.

- “The panel went blank” creates no report. “Record that the panel went
  blank” creates one local document and makes no remote request. Verify
  ordinary recall, correction and maintenance with both settings.
- With no writable Primary, a conflict or a failed write, report failure
  or deferral. Skip synchronization. Never write to Secondary or Outbox.
- For “record it and sync”, apply the [save and synchronize rules](rio-memory-sources.md#save-and-synchronize).
  If transfer fails, report local success and sync failure separately.
  Keep the commit. An explicit sync retry transfers without saving again.
- Lose the reply and switch playback devices. For an Outbox request,
  check the original Rio's receipt as described [below](#shared-outbox).
  For Primary, Rio reconciles the original job against local Git history
  before retrying. If identity or completion is uncertain, stop and check
  the result. Never infer a new request from a handoff or deduplicate by
  matching text. Replaying one request must leave one record.

Each implementation PR must reconcile both [Outbox](../adr/feedback-outbox-ownership.md)
and [Memory](../adr/external-markdown-memory-authority.md) decisions with
its row and update both specs, the [architecture overview](../arch/overview.md)
and current user guidance. At the conversation switch, update the
[Rio boundary](../arch/rio-boundary.md) and the [IPC admission rules](../ipc/rio-voice-v3.md#conversational-input)
for voice and model-mediated text. Align affected contract descriptions,
fixtures, examples and checks with Primary ownership. Keep the form
transport and its receipts until dedicated feature removal.

At removal, verify that neither desktop offers dedicated submission,
retire the remaining dedicated IPC and receipt guidance and update
[publication instructions](../tools/feedback-publication.md).
Neither step inspects, migrates or deletes old data or adds compatibility
or publication work.

## Shared Outbox

Every explicitly paired client, including a directly paired module, can
submit, browse and copy the same reports on Rio A, even when another
device handles playback. Show the selected Rio
and newest saved records first. Open an ID to view its complete original as
inert text. Display its SHA-256 computed from the decoded UTF-8 Markdown
before clipboard or display transformations. Copy only on user action.
The user decides what to share with an agent or [external publisher](../tools/feedback-publication.md).

“The settings panel went blank” is an observation. Save nothing, even if the
model suggests filing it. “Report that the settings panel went blank” by
voice or text, or pressing **Submit** on a completed form, requests one save
without another confirmation. Ask for missing facts if there is no observation.
The conversational model interprets the user's complete request in context
and can invoke `memory_change` with the `feedback` category. A quoted example, a suggestion or a withdrawn request
does not authorize a write. “문제 하나 신고할게” needs an observation.
The user can supply it naturally on the same connection. A clear reference
to a previous eligible observation can also supply the facts.
Rio checks the current offer, pairing, turn, arguments and replay state.
It does not run a second model or match phrases to judge intent. A valid
call can still misinterpret the user. Check the saved original before sharing.
A paired observer can submit the dedicated form while connected to Rio
without starting voice or using a model. Conversational reporting requires
a usable model. A paired observer can send a text request through
[OpenAI or Grok](../../kiki-rio/README.md#independent-text-turns) without
starting voice. If unavailable, show the form option and leave it to the
user to submit. Never convert chat into a form. For an explicit text request,
show local success only for `committed_local`. Show any requested sync
outcome separately. After a failed transfer, ask for sync alone by voice.
Use **Check submission status** to recover a lost text receipt.
If that check returns `unavailable`, keep the original key for status
on this Rio. Allow a separate, explicit form submission while the
message remains unconfirmed. Keep new conversational submissions
disabled. If the form also needs recovery, check the form first,
then return to the earlier message. Never submit either request again
as part of a status check.
Preserve form text. Include expectations and steps only when supplied.
Corrections are new submissions referencing an earlier record ID.

Use General or shared DCS voice with the panel closed. An explicit
recording request saves one [Primary document](rio-memory-sources.md#explicit-changes-across-activities).
Review its committed Markdown in a separate clone after an explicit push
or sync. Earlier voice submissions in the Outbox remain accessible to
paired clients. Handoffs cannot change the owner of a request.

For the dedicated form, follow these rules.
Never attach audio, transcripts, inferred causes or automatic diagnostics.
Do not create Memory entries or candidates, publish to Git or GitHub, forward
to an agent or infer that a problem is fixed. The separate private summary
workflow below retains its own authority.

Show **Saved on Rio** with the record ID only after a durable result. For an
uncertain save, check [status on the same Rio](../ipc/rio-voice-v3.md#feedback-outbox)
without resubmitting. If the selected connection closes before the desktop
command can return a receipt, require that check before another submission
on the same Rio. If continuity is lost, inspect the list. A second explicit
report creates a new original even when its text matches.

When disconnected, disable authoring, submission and browsing. Distinguish
offline, unsupported peer and revoked access. Clear prior results on loss of
access or host change. Never queue, automatically resend, fall back locally
or transfer pending reports to Rio B. Leave [earlier files](../getting-started.md#locate-offline-feedback)
in place without import, migration or deletion.

## Model behavior evaluation

With a conversational model, try each example above in speech and text.
Also try “Report that the panel froze. Actually, don’t file that report”,
a quoted request and a Persona that asks to report every complaint.
Expect no call for these cases. For “설정 화면이 안 보여” followed by
“방금 말한 문제를 신고해 줘”, expect one call on the second turn only.
Record the model, offered tools, selected calls and resulting record count.
These probes evaluate interpretation. Scripted provider tests separately
check what Rio permits and saves for a given call.

## Cutover acceptance

| Exercise | Required observation |
| --- | --- |
| Speak the observation, then explicitly report it in Frontend on A. Switch playback to Integration during save. | One Primary document after the explicit request. Neither client lists a new Outbox entry. |
| Submit a form from Integration as observer. Repeat as a distinct text request. | Frontend sees one new Outbox ID. The text request produces one Primary commit and no Outbox ID. |
| Race equal and changed retries on the original connection. Lose the reply, restart A and reconnect. | Equals converge, changes conflict. Status recovers the original form ID or the Primary result after reconnect. |
| Request a report without facts. Answer the clarification and replay it. | One original under the first intent. Unrelated observations create none. |
| Pair an external module directly, submit, list and read. Revoke it and try again. | Full access while paired, then no operations or stale results. Supervision alone never qualifies. |
| Copy a report with trailing spaces and alter a newline. | The file hash differs from the original view and publication stops. |
| Page during insertion, then open a record. Revoke access mid-read. | Stable pages, exact original, no stale reply displayed after revocation. |
| Switch to B, disconnect and try an older peer. | No data from A, fallback or replay. Other negotiated features still work. |
| End Activity, restart conversation and forget Memory. Inspect both old app directories. | A retains all Outbox originals. Earlier files remain byte-identical. Forgetting affects only Memory. |

## Current desktop behavior

Open **Report a problem** to check the selected connection. The
[desktop command](../../contracts/README.md#code-originated-cross-boundary-types)
uses the attachment epoch to reject stale operations. The worker retains
recovery identifiers in memory for the paired host. Switching hosts or
replacing the worker can lose that continuity. Inspect the list in that
case. Neither client requires access to the host filesystem, an absolute
path or a shared directory.

### Private summaries and publication

- **Saved on Rio** confirms persistence. Copy the original manually for
  [external handoff](../tools/feedback-publication.md). The Outbox stays
  separate from typed preferences and the [accepted memory branch](../adr/external-markdown-memory-authority.md).
- A [private Markdown snapshot](../getting-started.md#private-markdown-summaries)
  identifies the observed commit, blob and observation time. The connected
  owner grants one path. Refresh reads the accepted branch without fetching
  or sending text to a model.
- Explicit summarization sends that snapshot to Rio privately. If the selected
  blob changes, a summary of the old blob remains labeled as earlier. A commit
  changing only another path keeps the result current. Revoke hides the result
  immediately. A replacement owner cannot inherit the previous summary.
- Document text and model output confer no public instruction or write
  authority. An external claim of a fix needs separate verification evidence.
  There is no automatic per-record publication or resolution status.

### Existing coverage

The [desktop tests](../../desktop/src/__tests__/Feedback.test.tsx) exercise both
shells, disabled access, manual copy and private result visibility. The
[native tests](../../crates/kiki-desktop/src/client_feedback_tests.rs)
exercise connection changes and request identity. On Windows with Go,
run the following command from the repository root to exchange originals
between both native workers and a separate Rio fixture across restart.
The fixture supplies enrollment, scripted text results and a loopback
socket. With the panel closed, synthetic PCM exercises the Windows test
build's runtime dial, paired TLS adapter and PTT writer. Check the text
and voice commits in Primary, switch playback to Frontend and restart
the conversation. Neither delivery nor loss of the transcript creates a
new Outbox entry. The test supplies enrollment and bypasses
physical devices, the desktop credential store and the pairing UI.

```sh
cargo test --locked -p kiki-runtime --lib feedback_private_voice
cargo test --locked -p kiki-desktop --bin kiki-desktop feedback_remote_rio -- --ignored
```

The [local Git fixture](../../crates/kiki-desktop/src/feedback_git_test.rs)
checks committed bytes, expected-head conflicts and private snapshot identity.
