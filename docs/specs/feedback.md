# Feedback

Today, each desktop app saves its own [local originals](#current-desktop-behavior).
Rio now serves one persistent Markdown Outbox to negotiated clients.
The desktop switch to connected capture remains pending.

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
and can invoke `report_problem`. A quoted example, a suggestion or a withdrawn request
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
user to submit. Never convert chat into a form or save locally on failure.
Preserve form text. Include expectations and steps only when supplied.
Corrections are new submissions referencing an earlier record ID.

Never attach audio, transcripts, inferred causes or automatic diagnostics.
Do not create Memory entries or candidates, publish to Git or GitHub, forward
to an agent or infer that a problem is fixed. The separate private summary
workflow below retains its own authority.

Show **Saved on Rio** with the record ID only after a durable result. For an
uncertain save, check [status on the same Rio](../ipc/rio-voice-v3.md#feedback-outbox)
without resubmitting. If continuity is lost, inspect the list. A second explicit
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
| Speak the observation, then explicitly report it in Frontend on A. Switch playback to Integration during save. | Zero then one original. Both clients list the same ID and copy identical Markdown. |
| Submit a form from Integration as observer. Repeat as a distinct text request. | Frontend sees two new IDs. No app writes a local report. |
| Race equal and changed retries on the original connection. Lose the reply, restart A and reconnect. | Equals converge, changes conflict. Status alone recovers the original ID after reconnect. |
| Request a report without facts. Answer the clarification and replay it. | One original under the first intent. Unrelated observations create none. |
| Pair an external module directly, submit, list and read. Revoke it and try again. | Full access while paired, then no operations or stale results. Supervision alone never qualifies. |
| Copy a report with trailing spaces and alter a newline. | The file hash differs from the original view and publication stops. |
| Page during insertion, then open a record. Revoke access mid-read. | Stable pages, exact original, no stale reply displayed after revocation. |
| Switch to B, disconnect and try an older peer. | No data from A, fallback or replay. Other negotiated features still work. |
| End Activity, restart conversation and forget Memory. Inspect both old app directories. | A retains all originals. Earlier files remain byte-identical. No Memory or external effects. |

## Current desktop behavior

Choose **Report a problem**, enter a title and observation, then save locally.
Only explicit input belongs in the record. Kiki never attaches conversations,
audio or inferred diagnostics. A correction uses a new ID and references the
previous ID. Saved records survive navigation, conversation changes and restart.
Unsaved drafts survive navigation within the shell, but closing the app can
discard them.

The [registered native format and commands](../../contracts/README.md#code-originated-cross-boundary-types)
own serialization. The native client assigns the ID and time for a save attempt.
It limits the entire UTF-8/LF file to 16 KiB, flushes a staging file and
publishes without replacement under the application’s local data directory.
Only final Markdown files appear in **Local originals**. The receipt gives the
ID, local path, byte count and SHA-256 over the complete file.

On failure, keep the draft and pending ID. Shorten oversized input. After an
uncertain reply, retry unchanged or reopen the app and check the original by
ID. Identical bytes return the same receipt. Different bytes at the same ID
must fail without overwriting anything. Use a new correction for an existing
record. No automatic archival, deletion or publication occurs.

### Private summaries and publication

- **Saved locally** confirms only local persistence. Expand a record to copy
  its [external handoff](../tools/feedback-publication.md). The outbox stays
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
shells offline, lost replies and private result visibility. The [native tests](../../crates/kiki-desktop/src/feedback.rs)
check size, staging failure, retry and restart. The [local Git fixture](../../crates/kiki-desktop/src/feedback_git_test.rs)
checks committed bytes, expected-head conflicts and private snapshot identity.
Keep these boundaries intact when changing capture or summary behavior.
