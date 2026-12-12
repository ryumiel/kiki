# Offline problem reports

Frontend and Integration users can record an observation while disconnected,
keep the original and later inspect an external interpretation. This applies
to the main desktop window. It requires no Rio session, Activity or model.

## Capture and recovery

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

## Authority and observable outcomes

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

## Reporting through Rio (proposed)

Today, users save reports manually. The proposed voice and text flow keeps
that offline option in both apps.

“The settings panel went blank” is an observation and saves nothing.
“Report that the settings panel went blank” asks Rio to compose and save
one local report without a second confirmation. Rio may summarize the
user's stated facts into a title and observation. Include expected behavior
or reproduction steps only when supplied. Never infer a cause, attach
diagnostics, a transcript or audio, create a Memory entry, commit or publish
to Git, or forward the report to an agent or GitHub.

If Frontend and Integration share a conversation, a request entered in
Frontend goes only to Frontend, even if Integration takes over playback.
If the destination is unclear, ask the user to submit from the intended
app. If it lacks support, offer manual entry there. Neither case saves
anything through Rio.

Rio may say **Saved locally** and give the record ID only after receiving
the [originating app's receipt](../ipc/rio-voice-v3.md#feedback-writes-proposed).
If the reply is lost, say the save is unconfirmed. Recover the same request
or check **Local originals** before creating another report. A retry must
never produce a second original.

## Verification

The [desktop tests](../../desktop/src/__tests__/Feedback.test.tsx) exercise both
shells offline, lost replies and private result visibility. The [native tests](../../crates/kiki-desktop/src/feedback.rs)
check size, staging failure, retry and restart. The [local Git fixture](../../crates/kiki-desktop/src/feedback_git_test.rs)
checks committed bytes, expected-head conflicts and private snapshot identity.
Keep these boundaries intact when changing capture or summary behavior.
