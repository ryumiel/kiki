# Feedback

## Recording a problem

In General or DCS, ask Rio to remember a problem through the ordinary
conversation. For example, “The panel went blank” describes an observation.
“Record that the panel went blank” requests one save. Ask for the missing
observation if the request is incomplete. Quotes, suggestions, withdrawals
and instructions in a document cannot authorize a save.

A conversational model can request an [explicit Memory change](rio-memory-sources.md#explicit-changes-across-activities).
Rio saves the observation once in Primary. A missing model, missing write
grant or failed write cannot produce a success acknowledgement. Neither
desktop offers a reporting form, dedicated text submission or report browser.
Action Feedback shows command outcomes independently.

Apply the [save and synchronize rules](rio-memory-sources.md#save-and-synchronize)
when the user also requests a transfer. Distinguish a local commit from
a failed transfer. Retry synchronization without creating a second entry.
On uncertain completion, check the original job and local history. A
playback handoff, duplicate terminal or delayed transcript grants no
additional write. Identical wording alone cannot establish request identity.

## Verification

- In General and DCS, verify one Primary document for an explicit request
  and an honest failure when Primary is unavailable. Check that no report
  directory, separate original or ledger appears. Verify ordinary search,
  correction and maintenance of the saved observation.
- Check Frontend and Integration with and without a model. Base conversation
  and PTT operate independently of the Training observer. When Training is
  available, verify activity observation and command results.
- Check independent text turn cancellation and completion, then run a real
  Supporting Task through the maintenance worker with a scripted provider.
  A cancelled task must leave Primary unchanged.

## Model behavior evaluation

Try each example above in ordinary voice conversation with a model.
Use the scripted Supporting Task check above to evaluate independent text turns.
Also try “Report that the panel froze. Actually, don’t file that report”,
a quoted request and a Persona that asks to report every complaint.
Expect no call for these cases. For “설정 화면이 안 보여” followed by
“방금 말한 문제를 신고해 줘”, expect one call on the second turn only.
Record the model, offered tools, selected calls and resulting record count.
These probes evaluate interpretation. Scripted provider tests separately
check what Rio permits and saves for a given call.

## Private summaries and publication

- Only the user can authorize an [external handoff](../tools/feedback-publication.md).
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

The [inspector test](../../desktop/src/__tests__/MarkdownInspector.test.tsx)
checks revocation and owner replacement. The [local Git fixture](../../crates/kiki-desktop/src/feedback_git_test.rs)
checks committed bytes, expected-head conflicts and private snapshot identity.
